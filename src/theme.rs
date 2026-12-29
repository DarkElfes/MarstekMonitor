//! The look: shadcn/ui, neutral dark.

use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::{App, Hsla, Pixels, px, rgb, rgba};

pub const TITLE_BAR_HEIGHT: Pixels = px(48.);

/// Series colours, distinguishable with colour vision deficiencies on the card background.
pub fn battery() -> Hsla {
    rgb(0x199e70).into()
}

pub fn grid() -> Hsla {
    rgb(0x9085e9).into()
}

pub fn pv() -> Hsla {
    rgb(0xc98500).into()
}

pub fn apply(cx: &mut App) {
    Theme::change(ThemeMode::Dark, None, cx);
    Theme::update(cx, |theme| {
        theme.font_family = "Segoe UI".into();
        theme.font_size = px(14.);
        theme.radius = px(8.);
        theme.radius_lg = px(12.);
        theme.sheet.margin_top = TITLE_BAR_HEIGHT;

        let color = |hex| Hsla::from(rgb(hex));
        let c = &mut theme.colors;
        c.background = color(0x0a0a0a);
        c.foreground = color(0xfafafa);
        c.title_bar = c.background;
        c.group_box = color(0x171717); // the "card" of shadcn
        c.popover = color(0x171717);
        c.muted = color(0x262626);
        c.muted_foreground = color(0xa1a1a1);
        c.primary = color(0xe5e5e5);
        c.primary_foreground = color(0x171717);
        c.ring = color(0x737373);
        c.danger = color(0xff6467);
        c.success = color(0x00bc7d);
        c.warning = color(0xfe9a00);
        c.border = rgba(0xffffff1a).into();
        c.title_bar_border = c.border;
        c.input = rgba(0xffffff26).into();
        c.overlay = rgba(0x00000080).into();
    });
}
