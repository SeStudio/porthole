use iced::widget::{image, pin, stack};
use iced::{ContentFit, Element, Rectangle};

use super::{Message, radius_chip, supporter_banner};
use crate::gui::theme;

fn region(x: u32, y: u32, width: u32, height: u32) -> Rectangle<u32> {
    Rectangle {
        x,
        y,
        width,
        height,
    }
}

pub(super) fn train(tint: u8, w: f32, h: f32, phase: f32) -> Option<Element<'static, Message>> {
    let source = supporter_banner(theme::UNDERGROUND, tint, 5.0, 1200.0, (0.0, 1.0), false)?;
    let aspect = w / h.max(1.0);
    // Keep a full carriage in reserve so the last frame meets the first.
    let width = (240.0 * aspect).round().clamp(1.0, 932.0) as u32;
    let height = (width as f32 / aspect).round().clamp(1.0, 240.0) as u32;
    Some(
        image(source)
            .crop(region(
                (268.0 * phase) as u32,
                (240 - height) / 2,
                width,
                height,
            ))
            .width(w)
            .height(h)
            .content_fit(ContentFit::Fill)
            .border_radius(radius_chip())
            .into(),
    )
}

pub(super) fn equalizer(
    base: Element<'static, Message>,
    tint: u8,
    w: f32,
    h: f32,
    phase: f32,
) -> Element<'static, Message> {
    let Some(source) = supporter_banner(theme::EQUALIZER, tint, 5.0, 1200.0, (0.0, 1.0), false)
    else {
        return base;
    };
    // These seven columns of the original artwork contain the complete set of LED levels.
    let samples = [6, 0, 1, 2, 3, 9, 10];
    let aspect = ((w / h.max(1.0)).clamp(1.0, 40.0) * 2.0).round() * 0.5;
    let cut_w = (240.0 * aspect).min(1200.0).round();
    let cut_h = (1200.0 / aspect).min(240.0).round();
    let top = (240 - cut_h as u32) / 2;
    let from = top.max(82);
    let to = (top + cut_h as u32).min(158);
    let mut meters = stack![base].width(w).height(h);
    for column in 0..40 {
        let x = column * 30 + 7;
        if x + 16 > cut_w as u32 {
            break;
        }
        let angle = phase * std::f32::consts::TAU;
        let band = column as f32;
        let amplitude =
            3.0 + 1.8 * (angle - band * 0.59).sin() + 1.3 * (2.0 * angle + band * 0.88).sin();
        let sample = samples[amplitude.round().clamp(0.0, 6.0) as usize];
        let bar = image(source.clone())
            .crop(region(sample * 30 + 7, from, 16, to - from))
            .width(16.0 * w / cut_w)
            .height((to - from) as f32 * h / cut_h)
            .content_fit(ContentFit::Fill);
        meters = meters.push(
            pin(bar)
                .x(x as f32 * w / cut_w)
                .y((from - top) as f32 * h / cut_h),
        );
    }
    meters.into()
}

pub(super) fn thaw(
    base: Element<'static, Message>,
    w: f32,
    h: f32,
    phase: f32,
) -> Element<'static, Message> {
    let Some(source) = theme::sleet_texture() else {
        return base;
    };
    let width = (120.0 * w / h.max(1.0)).round().clamp(1.0, 1000.0) as u32;
    let height = (width as f32 * h / w.max(1.0)).round().clamp(1.0, 120.0) as u32;
    let weather = image(source)
        .crop(region(0, ((1.0 - phase) * 120.0) as u32, width, height))
        .width(w)
        .height(h)
        .content_fit(ContentFit::Fill)
        .border_radius(radius_chip());
    stack![base, weather].width(w).height(h).into()
}
