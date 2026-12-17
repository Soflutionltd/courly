//! Only bundled paths are rasterized. No network request or external font.
use super::document::{Design, escape, invalid, png, valid_color, web};
use resvg::{tiny_skia, usvg};

pub(super) struct Network {
    pub key: &'static str,
    pub name: &'static str,
    pub color_key: &'static str,
    color: &'static str,
    svg: &'static str,
}

pub(super) const NETWORKS: &[Network] = &[
    Network {
        key: "linkedin",
        name: "LinkedIn",
        color_key: "color_linkedin",
        color: "#0A66C2",
        svg: include_str!("brands/linkedin-in.svg"),
    },
    Network {
        key: "instagram",
        name: "Instagram",
        color_key: "color_instagram",
        color: "#D92D71",
        svg: include_str!("brands/instagram.svg"),
    },
    Network {
        key: "facebook",
        name: "Facebook",
        color_key: "color_facebook",
        color: "#1877F2",
        svg: include_str!("brands/facebook-f.svg"),
    },
    Network {
        key: "youtube",
        name: "YouTube",
        color_key: "color_youtube",
        color: "#FF0000",
        svg: include_str!("brands/youtube.svg"),
    },
    Network {
        key: "whatsapp",
        name: "WhatsApp",
        color_key: "color_whatsapp",
        color: "#128C7E",
        svg: include_str!("brands/whatsapp.svg"),
    },
    Network {
        key: "twitter",
        name: "X",
        color_key: "color_twitter",
        color: "#111111",
        svg: include_str!("brands/x-twitter.svg"),
    },
    Network {
        key: "tiktok",
        name: "TikTok",
        color_key: "color_tiktok",
        color: "#101010",
        svg: include_str!("brands/tiktok.svg"),
    },
    Network {
        key: "threads",
        name: "Threads",
        color_key: "color_threads",
        color: "#111111",
        svg: include_str!("brands/threads.svg"),
    },
    Network {
        key: "bluesky",
        name: "Bluesky",
        color_key: "color_bluesky",
        color: "#1185FE",
        svg: include_str!("brands/bluesky.svg"),
    },
    Network {
        key: "pinterest",
        name: "Pinterest",
        color_key: "color_pinterest",
        color: "#BD081C",
        svg: include_str!("brands/pinterest-p.svg"),
    },
    Network {
        key: "telegram",
        name: "Telegram",
        color_key: "color_telegram",
        color: "#229ED9",
        svg: include_str!("brands/telegram.svg"),
    },
    Network {
        key: "github",
        name: "GitHub",
        color_key: "color_github",
        color: "#181717",
        svg: include_str!("brands/github.svg"),
    },
    Network {
        key: "discord",
        name: "Discord",
        color_key: "color_discord",
        color: "#5865F2",
        svg: include_str!("brands/discord.svg"),
    },
    Network {
        key: "mastodon",
        name: "Mastodon",
        color_key: "color_mastodon",
        color: "#6364FF",
        svg: include_str!("brands/mastodon.svg"),
    },
    Network {
        key: "snapchat",
        name: "Snapchat",
        color_key: "color_snapchat",
        color: "#111111",
        svg: include_str!("brands/snapchat.svg"),
    },
    Network {
        key: "vimeo",
        name: "Vimeo",
        color_key: "color_vimeo",
        color: "#1AB7EA",
        svg: include_str!("brands/vimeo-v.svg"),
    },
];

impl Network {
    fn image(&self, color: &str, shape: &str) -> Result<String, String> {
        if !valid_color(color) {
            return Err(invalid());
        }
        let rgb = u32::from_str_radix(&color[1..], 16).map_err(|_| invalid())?;
        let tile = shape != "plain";
        let ink = if !tile {
            color
        } else if ((rgb >> 16) * 299 + ((rgb >> 8) & 255) * 587 + (rgb & 255) * 114) > 160_000 {
            "#111111"
        } else {
            "#ffffff"
        };
        let svg = self.svg.replace("currentColor", ink);
        let tree = usvg::Tree::from_str(&svg, &usvg::Options::default()).map_err(|_| invalid())?;
        let mut pixels = tiny_skia::Pixmap::new(72, 72).ok_or_else(invalid)?;
        if tile {
            let [_, red, green, blue] = rgb.to_be_bytes();
            let paint_color = tiny_skia::Color::from_rgba8(red, green, blue, 255);
            if shape == "circle" {
                let mut paint = tiny_skia::Paint::default();
                paint.set_color(paint_color);
                let path =
                    tiny_skia::PathBuilder::from_circle(36., 36., 36.).ok_or_else(invalid)?;
                pixels.fill_path(
                    &path,
                    &paint,
                    tiny_skia::FillRule::Winding,
                    tiny_skia::Transform::identity(),
                    None,
                );
            } else {
                pixels.fill(paint_color);
            }
        }
        let size = tree.size();
        let scale = (if tile { 42. } else { 66. }) / size.width().max(size.height());
        let transform = tiny_skia::Transform::from_scale(scale, scale).post_translate(
            (72. - size.width() * scale) * 0.5,
            (72. - size.height() * scale) * 0.5,
        );
        resvg::render(&tree, transform, &mut pixels.as_mut());
        let mut image = image::RgbaImage::new(72, 72);
        for (out, pixel) in image.pixels_mut().zip(pixels.pixels()) {
            let c = pixel.demultiply();
            *out = image::Rgba([c.red(), c.green(), c.blue(), c.alpha()]);
        }
        png(&image::DynamicImage::ImageRgba8(image))
    }
}
impl Design {
    pub(super) fn social_valid(&self) -> bool {
        matches!(
            self.get("social_mode"),
            "" | "brand" | "black" | "white" | "accent" | "text"
        ) && matches!(self.get("shape"), "" | "circle" | "square" | "plain")
            && NETWORKS.iter().all(|n| {
                (self.get(n.key).is_empty() || web(self.get(n.key)))
                    && (self.get(n.color_key).is_empty() || valid_color(self.get(n.color_key)))
            })
    }
    pub(super) fn social_html(&self, accent: &str) -> Result<String, String> {
        let mut links = Vec::new();
        for n in NETWORKS {
            let url = self.get(n.key);
            if url.is_empty() {
                continue;
            }
            let color = match self.get("social_mode") {
                "black" => "#000000",
                "white" => "#FFFFFF",
                "accent" => accent,
                _ if !self.get(n.color_key).is_empty() => self.get(n.color_key),
                _ => n.color,
            };
            let body = if matches!(self.get("social_mode"), "" | "text") {
                n.name.to_owned()
            } else {
                let shape = if self.get("shape").is_empty() {
                    "circle"
                } else {
                    self.get("shape")
                };
                let src = n.image(color, shape)?;
                let width = self.icon_size();
                format!(
                    r#"<img src="{src}" width="{width}" height="{width}" alt="{}" style="border:0;vertical-align:middle">"#,
                    n.name
                )
            };
            links.push(format!(
                r#"<a href="{}" style="color:{accent};text-decoration:none">{body}</a>"#,
                escape(url)
            ));
        }
        Ok(links.join(" &nbsp; "))
    }
    pub(super) fn icon_size(&self) -> u16 {
        self.sizes
            .get("social_size")
            .copied()
            .unwrap_or(22)
            .clamp(14, 40)
    }
}
