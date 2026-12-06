//! The Voltrus SCADA mark of the Voltrus icon family (direction A, "Plate":
//! a tile in the Monitor line's gradient, the V cut, the black plate with
//! "SC"), as the web client's favicons and the app icon draw it, rendered
//! from the icon family's SVG masters. The small variant (a bigger plate and
//! code) is for sizes under 32 points, where the full one's trace would be
//! noise. PNG, not SVG: GPUI's SVG images skip the RGBA to BGRA swap its other
//! image formats get, which turns the blue Monitor gradient orange.

use std::sync::{Arc, LazyLock};

use gpui::{Image, ImageFormat, IntoElement, Pixels, Styled, img, px};

static FULL: LazyLock<Arc<Image>> = LazyLock::new(|| {
    Arc::new(Image::from_bytes(
        ImageFormat::Png,
        include_bytes!("../../../assets/voltrus-scada-256.png").to_vec(),
    ))
});

static SMALL: LazyLock<Arc<Image>> = LazyLock::new(|| {
    Arc::new(Image::from_bytes(
        ImageFormat::Png,
        include_bytes!("../../../assets/voltrus-scada-small-64.png").to_vec(),
    ))
});

/// The mark, `size` points square.
pub fn scada_mark(size: Pixels) -> impl IntoElement {
    let image = if size < px(32.0) {
        SMALL.clone()
    } else {
        FULL.clone()
    };
    img(image).size(size).flex_none()
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_marks_are_pngs() {
        for png in [
            &include_bytes!("../../../assets/voltrus-scada-256.png")[..],
            &include_bytes!("../../../assets/voltrus-scada-small-64.png")[..],
        ] {
            assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        }
    }
}
