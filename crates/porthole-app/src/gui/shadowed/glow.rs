use iced::advanced::{graphics::text, image};
use iced::advanced::widget::text::State;
use iced::Size;

const PAD: u32 = 9;

/// The shaped word owns its halo for as long as that widget stays visible.
pub(super) struct Glow {
    text: String,
    paragraph: text::paragraph::Weak,
    style: u8,
    pub handle: image::Handle,
    pub size: Size,
}

impl Glow {
    pub fn matches(&self, face: &State<text::Paragraph>, style: u8) -> bool {
        self.style == style && self.text == face.content() && self.paragraph == face.raw().downgrade()
    }

    pub fn new(face: &State<text::Paragraph>, size: Size, style: u8) -> Option<Self> {
        if size.width <= 0.0 || size.height <= 0.0 || size.width > 1024.0 || size.height > 100.0 {
            return None;
        }
        let width = size.width.ceil() as u32 + 2 * PAD;
        let height = size.height.ceil() as u32 + 2 * PAD;
        let mut mask = ::image::GrayImage::new(width, height);
        {
            use text::cosmic_text::{Color, SwashCache};
            let mut fonts = text::font_system().write().ok()?;
            face.raw().buffer().draw(fonts.raw(), &mut SwashCache::new(), Color::rgb(255, 255, 255), |x, y, _, _, c| {
                let x = x + PAD as i32;
                let y = y + PAD as i32;
                if x >= 0 && y >= 0 && x < width as i32 && y < height as i32 {
                    let p = mask.get_pixel_mut(x as u32, y as u32);
                    p.0[0] = p.0[0].saturating_add(c.a());
                }
            });
        }
        let near = ::image::imageops::blur(&mask, 1.15);
        let far = ::image::imageops::blur(&mask, 3.35);
        let color = if style == 5 { [166, 69, 255] } else { [255, 108, 16] };
        let mut pixels = Vec::with_capacity((4 * width * height) as usize);
        for (&inner, &outer) in near.as_raw().iter().zip(far.as_raw()) {
            pixels.extend_from_slice(&color);
            pixels.push((1.38 * f32::from(inner) + 1.50 * f32::from(outer)).min(255.0) as u8);
        }
        Some(Self { text: face.content().to_owned(), paragraph: face.raw().downgrade(), style,
            handle: image::Handle::from_rgba(width, height, pixels), size: Size::new(width as f32, height as f32) })
    }

    pub fn inset(&self) -> f32 { PAD as f32 }
}
