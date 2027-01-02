//! A plugin's view in Material 3: what it asks for, at the steps the
//! language has. A plugin says what a thing is; the language says how it
//! looks, so none can opt out of it.

use super::{BODY_LARGE, BODY_MEDIUM, BODY_SMALL, CORNER_L, CORNER_L_PLUS, CORNER_M, CORNER_S, CORNER_XL, CORNER_XS, DISPLAY_LARGE, DISPLAY_MEDIUM, DISPLAY_SMALL, HEADLINE_LARGE, HEADLINE_MEDIUM, HEADLINE_SMALL, LABEL_LARGE, LABEL_MEDIUM, LABEL_SMALL, TITLE_LARGE, TITLE_MEDIUM, Type};

/// The nearest step of the type scale to text `px` tall, bold or not.
pub fn type_of(px: f32, bold: bool) -> Type {
    const PLAIN: [Type; 10] = [LABEL_SMALL, BODY_SMALL, BODY_MEDIUM, BODY_LARGE, HEADLINE_SMALL, HEADLINE_MEDIUM, HEADLINE_LARGE, DISPLAY_SMALL, DISPLAY_MEDIUM, DISPLAY_LARGE];
    const STRONG: [Type; 11] = [LABEL_SMALL, LABEL_MEDIUM, LABEL_LARGE, TITLE_MEDIUM, TITLE_LARGE, HEADLINE_SMALL, HEADLINE_MEDIUM, HEADLINE_LARGE, DISPLAY_SMALL, DISPLAY_MEDIUM, DISPLAY_LARGE];
    let steps: &[Type] = if bold { &STRONG } else { &PLAIN };
    nearest(px, steps.iter().copied(), |t| t.px).unwrap_or(BODY_MEDIUM)
}

/// The nearest corner of the shape scale to one `px` round.
pub fn corner_of(px: f32) -> f32 {
    nearest(px, [CORNER_XS, CORNER_S, CORNER_M, CORNER_L, CORNER_L_PLUS, CORNER_XL].into_iter(), |c| *c).unwrap_or(CORNER_M)
}

fn nearest<T>(to: f32, steps: impl Iterator<Item = T>, size: impl Fn(&T) -> f32) -> Option<T>
where
    T: Copy,
{
    steps.min_by(|a, b| (size(a) - to).abs().total_cmp(&(size(b) - to).abs()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_land_on_the_scales() {
        assert_eq!(type_of(12.0, false), BODY_SMALL);
        assert_eq!(type_of(16.0, true), TITLE_MEDIUM);
        assert_eq!(type_of(400.0, false), DISPLAY_LARGE);
        assert_eq!(type_of(10.0, true), LABEL_SMALL);
        assert_eq!(corner_of(1.0), CORNER_XS);
        assert_eq!(corner_of(14.0), CORNER_M);
        assert_eq!(corner_of(64.0), CORNER_XL);
    }
}
