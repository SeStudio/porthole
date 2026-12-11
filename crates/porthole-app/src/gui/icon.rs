//! App artwork. The embedded PNGs are rasterized from the SVG sources in assets/logo/.

fn decode(png: &[u8]) -> (Vec<u8>, u32, u32) {
    let mut reader = png::Decoder::new(png).read_info().expect("valid PNG");
    let mut pixels = vec![0u8; reader.output_buffer_size()];
    let info = reader.next_frame(&mut pixels).expect("decode PNG");
    pixels.truncate(info.buffer_size());
    (pixels, info.width, info.height)
}

pub fn rgba() -> (Vec<u8>, u32, u32) {
    decode(include_bytes!("../../assets/icon.png"))
}

pub fn mark_rgba() -> (Vec<u8>, u32, u32) {
    decode(include_bytes!("../../assets/mark.png"))
}

pub fn window_icon() -> Option<iced::window::Icon> {
    let (pixels, width, height) = rgba();
    iced::window::icon::from_rgba(pixels, width, height).ok()
}

#[cfg(test)]
mod tests {
    #[test]
    fn icon_decodes_to_rgba() {
        let (pixels, width, height) = super::rgba();
        assert!(width > 0 && height > 0);
        assert_eq!(pixels.len(), (width * height * 4) as usize);
    }
}
