//! Rasterize the SVG planes once, then move the textures at window resolution.
use super::{BLUR_SCALE, RASTER_WIDTH, rasterize_svg, to_handle};
use iced::advanced::{
    image::{self, Image},
    layout::{self, Layout},
    renderer,
    widget::{Tree, Widget},
};
use iced::{Length, Rectangle, Size, mouse};
use std::sync::Arc;

#[derive(Clone, Copy, Debug)]
enum Plane {
    FarSnow,
    MidSnow,
    NearSnow,
    Curtain(u8),
    Light {
        curtain: u8,
        band: usize,
        bounds: Rectangle,
    },
    Foreground,
}

const PLANES: [(&str, Plane); 7] = [
    ("weather-snow-far", Plane::FarSnow),
    ("weather-snow-mid", Plane::MidSnow),
    ("weather-snow-near", Plane::NearSnow),
    ("weather-curtain", Plane::Curtain(0)),
    ("weather-curtain-middle", Plane::Curtain(1)),
    ("weather-curtain-east", Plane::Curtain(2)),
    ("weather-foreground", Plane::Foreground),
];

#[derive(Clone, Debug)]
pub struct Weather {
    planes: Arc<[(Plane, image::Handle)]>,
    aspect: f32,
}

pub fn separate(
    svg: &str,
    blur: f32,
    width: u32,
) -> Result<Option<(Weather, image::Handle)>, String> {
    if !svg.contains("id=\"weather-") {
        return Ok(None);
    }
    let doc = resvg::usvg::roxmltree::Document::parse(svg).map_err(|e| e.to_string())?;
    let root = doc.root_element();
    let defs = root
        .children()
        .find(|n| n.has_tag_name("defs"))
        .map_or("", |n| &svg[n.range()]);
    let mut base = svg.to_owned();
    let mut planes = Vec::new();
    let mut aspect = 1.0;
    let mut ranges = Vec::new();
    for node in root.children().filter(|n| n.has_tag_name("g")) {
        let Some((_, kind)) = PLANES
            .iter()
            .find(|(id, _)| Some(*id) == node.attribute("id"))
        else {
            continue;
        };
        let plane = format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:xlink=\"http://www.w3.org/1999/xlink\" viewBox=\"{}\">{}{}</svg>",
            root.attribute("viewBox")
                .ok_or("weather scene needs a viewBox")?,
            defs,
            &svg[node.range()]
        );
        let mut img = rasterize_svg(plane.as_bytes(), width)?;
        aspect = img.width() as f32 / img.height() as f32;
        if blur > 0.0 {
            img = image_blur(img, blur * width as f32 / RASTER_WIDTH as f32);
        }
        if let Plane::Curtain(index) = kind {
            split_curtain(&mut planes, *index, &img);
        } else {
            planes.push((*kind, to_handle(img)));
        }
        ranges.push(node.range());
    }
    if planes.is_empty() {
        return Ok(None);
    }
    for range in ranges.into_iter().rev() {
        base.replace_range(range, "");
    }
    let mut img = rasterize_svg(base.as_bytes(), width)?;
    if blur > 0.0 {
        img = image_blur(img, blur * width as f32 / RASTER_WIDTH as f32);
    }
    Ok(Some((
        Weather {
            planes: planes.into(),
            aspect,
        },
        to_handle(img),
    )))
}

const LIGHT_BANDS: usize = 7;

/// Adjacent light bands feather into one another. Both renderers can animate their
/// opacity without clipping, re-uploading pixels, or drawing the entire sky for each band.
fn split_curtain(planes: &mut Vec<(Plane, image::Handle)>, curtain: u8, img: &::image::RgbaImage) {
    let (width, height) = img.dimensions();
    let step = width as f32 / (LIGHT_BANDS - 1) as f32;
    for band in 0..LIGHT_BANDS {
        let center = band as f32 * step;
        let left = (center - step).floor().max(0.0) as u32;
        let right = (center + step).ceil().min(width as f32) as u32;
        let mut tile = ::image::imageops::crop_imm(img, left, 0, right - left, height).to_image();
        let (mut top, mut bottom) = (height, 0);
        for (x, y, pixel) in tile.enumerate_pixels_mut() {
            let t = (1.0 - ((left + x) as f32 - center).abs() / step).clamp(0.0, 1.0);
            pixel[3] = (f32::from(pixel[3]) * t * t * (3.0 - 2.0 * t)).round() as u8;
            if pixel[3] != 0 {
                top = top.min(y);
                bottom = bottom.max(y + 1);
            }
        }
        if bottom <= top {
            continue;
        }
        let tile =
            ::image::imageops::crop_imm(&tile, 0, top, right - left, bottom - top).to_image();
        let bounds = Rectangle {
            x: left as f32 / width as f32,
            width: (right - left) as f32 / width as f32,
            y: top as f32 / height as f32,
            height: (bottom - top) as f32 / height as f32,
        };
        planes.push((
            Plane::Light {
                curtain,
                band,
                bounds,
            },
            to_handle(tile),
        ));
    }
}

fn image_blur(img: ::image::RgbaImage, blur: f32) -> ::image::RgbaImage {
    ::image::DynamicImage::ImageRgba8(img)
        .blur(blur * BLUR_SCALE)
        .into_rgba8()
}

pub struct Drawing(pub Weather, pub u32);

impl<M> Widget<M, iced::Theme, iced::Renderer> for Drawing {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(
        &mut self,
        _: &mut Tree,
        _: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        layout::atomic(limits, Length::Fill, Length::Fill)
    }

    fn draw(
        &self,
        _: &Tree,
        renderer: &mut iced::Renderer,
        _: &iced::Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        _: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let b = layout.bounds();
        if let Some(clip) = b.intersection(viewport) {
            self.0.paint(renderer, self.1, b, clip);
        }
    }
}

impl Weather {
    pub fn paint<R: image::Renderer<Handle = image::Handle>>(
        &self,
        renderer: &mut R,
        frame: u32,
        b: Rectangle,
        clip: Rectangle,
    ) {
        let w = b.width.max(b.height * self.aspect);
        let h = w / self.aspect;
        let rect = Rectangle {
            x: b.center_x() - w / 2.0,
            y: b.center_y() - h / 2.0,
            width: w,
            height: h,
        };
        // All plane velocities complete whole periods in 120 seconds.
        let phase = (frame % 3600) as f32 / 3600.0;
        let wave = (phase * std::f32::consts::TAU * 10.0).sin();
        for (plane, handle) in self.planes.iter() {
            let mut draw = |dx: f32, dy: f32| {
                let dst = Rectangle {
                    x: rect.x + dx * w,
                    y: rect.y + dy * h,
                    ..rect
                };
                if dst.intersects(&clip) {
                    renderer.draw_image(Image::new(handle.clone()), dst, clip);
                }
            };
            match plane {
                Plane::Foreground => draw(0.0, 0.0),
                Plane::Light {
                    curtain,
                    band,
                    bounds,
                } => {
                    let t = phase * std::f32::consts::TAU;
                    let row = f32::from(*curtain);
                    let drift = (t * (8.0 + row) + row).sin() * 0.012;
                    let x = *band as f32 / (LIGHT_BANDS - 1) as f32;
                    let green = 0.5 + 0.5 * (t * 11.0 - x * 3.0).cos();
                    let strength = if *curtain == 2 {
                        0.84 - 0.32 * green
                    } else {
                        0.65 + 0.35 * green
                    };
                    let light =
                        super::aurora_light(phase * (18.0 + row * 2.0) - x * 1.18 - f32::from(*curtain) * 0.17);
                    let dst = Rectangle {
                        x: rect.x + w * (bounds.x * 1.028 - 0.014 - drift),
                        y: rect.y + h * (bounds.y + 0.012 * (t * (10.0 + row) + x * 3.0 + row).sin()),
                        width: w * 1.028 * bounds.width,
                        height: h * bounds.height,
                    };
                    if dst.intersects(&clip) {
                        renderer.draw_image(
                            Image::new(handle.clone()).opacity(strength * (0.21 + 0.79 * light)),
                            dst,
                            clip,
                        );
                    }
                }
                Plane::Curtain(_) => unreachable!("curtains are split during loading"),
                layer => {
                    let (wind, fall, gust) = match layer {
                        Plane::FarSnow => (4.0, 22.0, 0.012),
                        Plane::MidSnow => (13.0, 49.0, 0.025),
                        _ => (28.0, 100.0, 0.046),
                    };
                    let dx = (phase * wind + wave * gust).rem_euclid(1.0);
                    let dy = (phase * fall).fract();
                    for x in [dx - 1.0, dx] {
                        for y in [dy - 1.0, dy] {
                            draw(x, y);
                        }
                    }
                }
            }
        }
    }
}
