//! Render the same labels on one renderer as its window moves between displays.
#![cfg(all(target_os = "macos", not(feature = "software-render")))]

#[path = "../src/font.rs"]
mod font;

use iced::advanced::{Layout, Renderer as _, graphics, layout, mouse, renderer, widget};
use iced::{Color, Element, Rectangle, Renderer, Size, Theme};

fn sample(renderer: &mut Renderer, window: f32, application: f32, dark: bool) -> Vec<u8> {
    let scale = renderer::Scale {
        window,
        application,
    };
    let dimensions = match scale.total() {
        1.0 => Size::new(320, 152),
        2.0 => Size::new(640, 304),
        other => panic!("No sample dimensions for {other}"),
    };
    let viewport = graphics::Viewport::with_physical_size(dimensions, scale);
    let bounds = Rectangle::with_size(viewport.logical_size());
    renderer.reset(bounds);
    renderer.hint(scale);
    let background = if dark {
        iced::color!(0x17181c)
    } else {
        Color::WHITE
    };
    let theme = if dark { Theme::Dark } else { Theme::Light };
    // The renderer only retains weak references to the shaped paragraphs.
    let mut trees = Vec::new();
    for (index, (icon, label, size)) in [
        ("\u{e0f7}", "Inbox", 14.0),
        ("\u{e152}", "Sent messages", 13.0),
        ("\u{e041}", "Archive", 13.0),
        ("\u{e12d}", "Attachments", 12.0),
        ("\u{e151}", "Search messages", 12.0),
    ]
    .into_iter()
    .enumerate()
    {
        let color = match (dark, index < 3) {
            (false, true) => iced::color!(0x343640),
            (false, false) => iced::color!(0x868893),
            (true, true) => iced::color!(0xdddddf),
            (true, false) => iced::color!(0x9698a3),
        };
        for (left, content, face, pixels) in [
            (16.5, icon, font::ICON, 14.0),
            (44.0, label, font::text(), size),
        ] {
            let mut element: Element<'_, ()> = iced::widget::text(content)
                .font(face)
                .size(pixels)
                .color(color)
                .into();
            let mut tree = widget::Tree::new(element.as_widget());
            element.as_widget_mut().layout(
                &mut tree,
                renderer,
                &layout::Limits::new(Size::ZERO, bounds.size()),
            );
            let top = 9.0 + index as f32 * 28.0 + (18.0 - tree.size.height) * 0.5;
            element.as_widget().draw(
                &tree,
                renderer,
                &theme,
                &renderer::Style::default(),
                Layout::new(tree.size).move_to([left, top]),
                mouse::Cursor::Unavailable,
                &bounds,
            );
            trees.push(tree);
        }
    }
    let pixels = renderer.screenshot(&viewport, background);
    assert!(
        pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|pixel| **pixel != pixels[..4])
            .count()
            > 400,
        "Empty text render"
    );
    pixels
}

// Total contrast against the background in either the icon or the label column.
fn contrast(pixels: &[u8], columns: std::ops::Range<usize>) -> u64 {
    pixels
        .as_chunks::<{ 320 * 4 }>()
        .0
        .iter()
        .map(|row| {
            row[columns.start * 4..columns.end * 4]
                .as_chunks::<4>()
                .0
                .iter()
                .map(|pixel| u64::from(pixel[1].abs_diff(pixels[1])))
                .sum::<u64>()
        })
        .sum()
}

#[tokio::test]
async fn scale_follows_the_window() {
    for bytes in font::load() {
        graphics::text::font_system()
            .write()
            .expect("Write font system")
            .load_font(bytes);
    }
    let mut renderer =
        <Renderer as renderer::Headless>::new(renderer::Settings::default(), Some("wgpu"))
            .await
            .expect("Metal renderer");
    for dark in [false, true] {
        let retina = sample(&mut renderer, 2.0, 1.0, dark);
        let standard = sample(&mut renderer, 1.0, 1.0, dark);
        // Identical physical font size, but a Retina window with reduced zoom.
        // Using total scale instead of backing scale would apply the fix to both.
        let control = sample(&mut renderer, 2.0, 0.5, dark);
        let fractional = sample(&mut renderer, 1.25, 0.8, dark);
        assert!(
            fractional == control,
            "Unexpected correction at a fractional scale"
        );
        for columns in [0..36, 36..320] {
            let original = contrast(&control, columns.clone());
            let adjusted = contrast(&standard, columns);
            assert!(
                original > 0 && adjusted > original,
                "Expected stronger standard-density contrast, got {adjusted} vs {original}"
            );
        }
        let returned = sample(&mut renderer, 2.0, 1.0, dark);
        assert!(
            retina == returned,
            "Retina changed after a display transition"
        );
        if let Some(directory) = std::env::var_os("COURLY_RENDER_SAMPLES") {
            for (factor, pixels) in [(1, &standard), (2, &retina)] {
                let mode = if dark { "dark" } else { "light" };
                let path = std::path::Path::new(&directory).join(format!("{mode}-{factor}.png"));
                image::save_buffer(
                    path,
                    pixels,
                    320 * factor,
                    152 * factor,
                    image::ColorType::Rgba8,
                )
                .expect("Save display sample");
            }
        }
    }
}
