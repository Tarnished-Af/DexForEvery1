use crate::viewer::renderer::RectF;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HudButton {
    Grab,
    Audio,
    Screen,
    Shot,
    Fullscreen,
    Disconnect,
}

#[derive(Debug, Clone, Copy)]
pub struct HudView {
    pub fps: f32,
    pub rtt_ms: f32,
    pub audio_enabled: bool,
    pub screen_off: bool,
    pub fullscreen: bool,
    pub shot_saved: bool,
}

pub struct HudState {
    pub visible: bool,
    pub hovered: Option<HudButton>,
    pub pointer_in_pill: bool,
    pub last_activity: Instant,
    pub shot_saved_until: Option<Instant>,
    pub pill_rect: RectF,
    pub stats_rect: RectF,
    pub divider_x: f32,
    pub buttons: [(HudButton, RectF); 6],
}

const PILL_TOP: f32 = 10.0;
const PILL_HEIGHT: f32 = 36.0;
const PILL_PAD_X: f32 = 12.0;
const STATS_W: f32 = 118.0;
const DIVIDER_GAP: f32 = 10.0;
const BTN_H: f32 = 26.0;
const BTN_GAP: f32 = 6.0;
const TOP_HOVER_STRIP_PX: f32 = 16.0;
const AUTO_HIDE_DELAY: Duration = Duration::from_secs(2);
const SHOT_FLASH_DURATION: Duration = Duration::from_millis(1500);

const BUTTON_SPECS: [(HudButton, f32); 6] = [
    (HudButton::Grab, 58.0),
    (HudButton::Audio, 62.0),
    (HudButton::Screen, 72.0),
    (HudButton::Shot, 58.0),
    (HudButton::Fullscreen, 76.0),
    (HudButton::Disconnect, 84.0),
];

impl HudState {
    pub fn new(client_w: u32) -> Self {
        let mut s = Self {
            visible: true,
            hovered: None,
            pointer_in_pill: false,
            last_activity: Instant::now(),
            shot_saved_until: None,
            pill_rect: RectF::ZERO,
            stats_rect: RectF::ZERO,
            divider_x: 0.0,
            buttons: [
                (HudButton::Grab, RectF::ZERO),
                (HudButton::Audio, RectF::ZERO),
                (HudButton::Screen, RectF::ZERO),
                (HudButton::Shot, RectF::ZERO),
                (HudButton::Fullscreen, RectF::ZERO),
                (HudButton::Disconnect, RectF::ZERO),
            ],
        };
        s.recompute_layout(client_w);
        s
    }

    pub fn recompute_layout(&mut self, client_w: u32) {
        let buttons_w: f32 = BUTTON_SPECS.iter().map(|(_, w)| *w).sum::<f32>()
            + BTN_GAP * (BUTTON_SPECS.len().saturating_sub(1) as f32);
        let pill_w = PILL_PAD_X + STATS_W + DIVIDER_GAP + buttons_w + PILL_PAD_X;
        let left = ((client_w as f32 - pill_w) * 0.5).max(8.0).floor();
        let top = PILL_TOP;
        self.pill_rect = RectF::new(left, top, left + pill_w, top + PILL_HEIGHT);

        let stats_left = left + PILL_PAD_X;
        self.stats_rect = RectF::new(stats_left, top, stats_left + STATS_W, top + PILL_HEIGHT);
        self.divider_x = stats_left + STATS_W + (DIVIDER_GAP * 0.5).floor();

        let btn_top = top + ((PILL_HEIGHT - BTN_H) * 0.5).floor();
        let mut x = stats_left + STATS_W + DIVIDER_GAP;
        for (i, &(btn, w)) in BUTTON_SPECS.iter().enumerate() {
            self.buttons[i] = (btn, RectF::new(x, btn_top, x + w, btn_top + BTN_H));
            x += w + BTN_GAP;
        }
    }

    pub fn hit_test(&self, x: f32, y: f32) -> Option<HudButton> {
        if !self.visible {
            return None;
        }
        for &(btn, rect) in &self.buttons {
            if rect.contains(x, y) {
                return Some(btn);
            }
        }
        None
    }

    pub fn contains_point(&self, x: f32, y: f32) -> bool {
        self.visible && self.pill_rect.contains(x, y)
    }

    pub fn on_grab_changed(&mut self, grabbed: bool) {
        if grabbed {
            self.visible = false;
            self.hovered = None;
            self.pointer_in_pill = false;
        } else {
            self.visible = true;
            self.last_activity = Instant::now();
        }
    }

    /// Updates visibility and hover state for an ungrabbed pointer position.
    /// Returns `true` if the HUD needs to be redrawn.
    pub fn on_mouse_move(&mut self, x: f32, y: f32, grabbed: bool) -> bool {
        if grabbed {
            let was_vis = self.visible;
            self.visible = false;
            self.hovered = None;
            self.pointer_in_pill = false;
            return was_vis;
        }

        let prev_vis = self.visible;
        let prev_hover = self.hovered;

        let in_top_strip = y >= 0.0 && y <= TOP_HOVER_STRIP_PX;
        if in_top_strip {
            self.visible = true;
            self.last_activity = Instant::now();
        }

        self.pointer_in_pill = self.visible && self.pill_rect.contains(x, y);
        if self.pointer_in_pill {
            self.last_activity = Instant::now();
        }

        self.hovered = self.hit_test(x, y);
        prev_vis != self.visible || prev_hover != self.hovered
    }

    pub fn on_mouse_leave(&mut self) -> bool {
        let changed = self.hovered.is_some();
        self.pointer_in_pill = false;
        self.hovered = None;
        changed
    }

    pub fn mark_shot_saved(&mut self) {
        self.shot_saved_until = Some(Instant::now() + SHOT_FLASH_DURATION);
        self.last_activity = Instant::now();
    }

    pub fn is_shot_saved(&self) -> bool {
        self.shot_saved_until
            .map(|until| Instant::now() < until)
            .unwrap_or(false)
    }

    /// Handles the 2 s auto-hide timer and the "Saved" flash expiration.
    /// Returns `true` if the HUD visual state changed.
    pub fn tick(&mut self, grabbed: bool) -> bool {
        let mut changed = false;
        if grabbed {
            if self.visible {
                self.visible = false;
                self.hovered = None;
                self.pointer_in_pill = false;
                changed = true;
            }
            return changed;
        }

        if let Some(until) = self.shot_saved_until {
            if Instant::now() >= until {
                self.shot_saved_until = None;
                changed = true;
            }
        }

        if self.visible && !self.pointer_in_pill && self.last_activity.elapsed() >= AUTO_HIDE_DELAY
        {
            self.visible = false;
            self.hovered = None;
            changed = true;
        }
        changed
    }
}

#[cfg(windows)]
pub mod win {
    use super::{HudButton, HudState, HudView};
    use crate::viewer::renderer::RectF;
    use windows::core::w;
    use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_RECT_F};
    use windows::Win32::Graphics::Direct2D::{
        D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ROUNDED_RECT, ID2D1DeviceContext, ID2D1SolidColorBrush,
    };
    use windows::Win32::Graphics::DirectWrite::{
        IDWriteFactory, IDWriteTextFormat, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
        DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_SEMI_BOLD,
        DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER,
        DWRITE_WORD_WRAPPING_NO_WRAP,
    };

    pub struct HudRenderer {
        stats_fmt: IDWriteTextFormat,
        btn_fmt: IDWriteTextFormat,
    }

    impl HudRenderer {
        pub unsafe fn create(dwrite: &IDWriteFactory) -> Option<Self> {
            let stats_fmt = dwrite
                .CreateTextFormat(
                    w!("Segoe UI"),
                    None,
                    DWRITE_FONT_WEIGHT_MEDIUM,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    11.5,
                    w!("en-us"),
                )
                .ok()?;
            let _ = stats_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = stats_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = stats_fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);

            let btn_fmt = dwrite
                .CreateTextFormat(
                    w!("Segoe UI"),
                    None,
                    DWRITE_FONT_WEIGHT_SEMI_BOLD,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    11.5,
                    w!("en-us"),
                )
                .ok()?;
            let _ = btn_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = btn_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = btn_fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);

            Some(Self { stats_fmt, btn_fmt })
        }

        pub unsafe fn draw(
            &self,
            ctx: &ID2D1DeviceContext,
            brush: &ID2D1SolidColorBrush,
            hud: &HudState,
            view: &HudView,
        ) {
            // Pill container (Fluent dark acrylic look)
            let pill_rr = D2D1_ROUNDED_RECT {
                rect: to_d2d_rect(hud.pill_rect),
                radiusX: 18.0,
                radiusY: 18.0,
            };
            brush.SetColor(&rgba(0.08, 0.10, 0.14, 0.88));
            ctx.FillRoundedRectangle(&pill_rr, brush);
            brush.SetColor(&rgba(1.0, 1.0, 1.0, 0.16));
            ctx.DrawRoundedRectangle(&pill_rr, brush, 1.0, None);

            // Live FPS · RTT ms telemetry
            let stats_text = format!("{:.0} fps · {:.1} ms", view.fps, view.rtt_ms);
            let stats_u16: Vec<u16> = stats_text.encode_utf16().collect();
            let stats_rect = to_d2d_rect(hud.stats_rect);
            brush.SetColor(&rgba(0.86, 0.90, 0.96, 0.92));
            ctx.DrawText(
                &stats_u16,
                &self.stats_fmt,
                &stats_rect,
                brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                Default::default(),
            );

            // Subtle vertical divider
            let div_rect = D2D_RECT_F {
                left: hud.divider_x,
                top: hud.pill_rect.top + 8.0,
                right: hud.divider_x + 1.0,
                bottom: hud.pill_rect.bottom - 8.0,
            };
            brush.SetColor(&rgba(1.0, 1.0, 1.0, 0.14));
            ctx.FillRectangle(&div_rect, brush);

            // Buttons
            for &(btn, rect) in &hud.buttons {
                let hovered = hud.hovered == Some(btn);
                let (label, fill, border, text_col) = button_style(btn, view, hovered);

                let btn_rr = D2D1_ROUNDED_RECT {
                    rect: to_d2d_rect(rect),
                    radiusX: 13.0,
                    radiusY: 13.0,
                };
                brush.SetColor(&fill);
                ctx.FillRoundedRectangle(&btn_rr, brush);
                if border.a > 0.0 {
                    brush.SetColor(&border);
                    ctx.DrawRoundedRectangle(&btn_rr, brush, 1.0, None);
                }

                let label_u16: Vec<u16> = label.encode_utf16().collect();
                let d2d_rect = to_d2d_rect(rect);
                brush.SetColor(&text_col);
                ctx.DrawText(
                    &label_u16,
                    &self.btn_fmt,
                    &d2d_rect,
                    brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    Default::default(),
                );
            }
        }
    }

    fn button_style(
        btn: HudButton,
        view: &HudView,
        hovered: bool,
    ) -> (&'static str, D2D1_COLOR_F, D2D1_COLOR_F, D2D1_COLOR_F) {
        let text_white = rgba(0.95, 0.97, 1.0, 0.96);
        let text_muted = rgba(0.76, 0.80, 0.88, 0.92);
        let no_border = rgba(0.0, 0.0, 0.0, 0.0);

        match btn {
            HudButton::Grab => {
                let fill = if hovered {
                    rgba(0.24, 0.52, 0.96, 0.95)
                } else {
                    rgba(0.18, 0.44, 0.88, 0.85)
                };
                ("Grab", fill, rgba(0.45, 0.70, 1.0, 0.40), text_white)
            }
            HudButton::Audio => {
                let fill = if view.audio_enabled {
                    if hovered {
                        rgba(0.18, 0.48, 0.84, 0.48)
                    } else {
                        rgba(0.16, 0.42, 0.76, 0.34)
                    }
                } else if hovered {
                    rgba(1.0, 1.0, 1.0, 0.14)
                } else {
                    rgba(1.0, 1.0, 1.0, 0.06)
                };
                let text = if view.audio_enabled {
                    text_white
                } else {
                    text_muted
                };
                ("Audio", fill, no_border, text)
            }
            HudButton::Screen => {
                let label = if view.screen_off { "Scr On" } else { "Scr Off" };
                let fill = if view.screen_off {
                    if hovered {
                        rgba(0.18, 0.48, 0.84, 0.48)
                    } else {
                        rgba(0.16, 0.42, 0.76, 0.34)
                    }
                } else if hovered {
                    rgba(1.0, 1.0, 1.0, 0.14)
                } else {
                    rgba(1.0, 1.0, 1.0, 0.06)
                };
                let text = if view.screen_off {
                    text_white
                } else {
                    text_muted
                };
                (label, fill, no_border, text)
            }
            HudButton::Shot => {
                if view.shot_saved {
                    (
                        "Saved",
                        rgba(0.12, 0.62, 0.38, 0.75),
                        rgba(0.32, 0.86, 0.56, 0.45),
                        text_white,
                    )
                } else {
                    let fill = if hovered {
                        rgba(1.0, 1.0, 1.0, 0.14)
                    } else {
                        rgba(1.0, 1.0, 1.0, 0.06)
                    };
                    ("Shot", fill, no_border, text_white)
                }
            }
            HudButton::Fullscreen => {
                let label = if view.fullscreen { "Window" } else { "Fullscr" };
                let fill = if hovered {
                    rgba(1.0, 1.0, 1.0, 0.14)
                } else {
                    rgba(1.0, 1.0, 1.0, 0.06)
                };
                (label, fill, no_border, text_white)
            }
            HudButton::Disconnect => {
                let fill = if hovered {
                    rgba(0.86, 0.22, 0.26, 0.90)
                } else {
                    rgba(0.74, 0.18, 0.22, 0.42)
                };
                ("Disconnect", fill, rgba(0.95, 0.36, 0.38, 0.35), text_white)
            }
        }
    }

    #[inline]
    fn rgba(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
        D2D1_COLOR_F { r, g, b, a }
    }

    #[inline]
    fn to_d2d_rect(r: RectF) -> D2D_RECT_F {
        D2D_RECT_F {
            left: r.left,
            top: r.top,
            right: r.right,
            bottom: r.bottom,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hud_hit_test_and_grab_hiding() {
        let mut hud = HudState::new(1280);
        assert!(hud.visible);

        // Hit-test every button center
        for &(btn, rect) in &hud.buttons {
            let cx = (rect.left + rect.right) * 0.5;
            let cy = (rect.top + rect.bottom) * 0.5;
            assert_eq!(hud.hit_test(cx, cy), Some(btn));
        }

        // Grab hides HUD and disables hit-testing
        hud.on_grab_changed(true);
        assert!(!hud.visible);
        let (_, grab_rect) = hud.buttons[0];
        assert_eq!(
            hud.hit_test(
                (grab_rect.left + grab_rect.right) * 0.5,
                (grab_rect.top + grab_rect.bottom) * 0.5,
            ),
            None
        );

        // Ungrab shows HUD again
        hud.on_grab_changed(false);
        assert!(hud.visible);
    }

    #[test]
    fn hud_top_strip_hover_reveals_when_ungrabbed() {
        let mut hud = HudState::new(1280);
        hud.visible = false;
        assert!(!hud.on_mouse_move(640.0, 100.0, false));
        assert!(!hud.visible);

        // Hovering inside top 16 px strip reveals pill
        assert!(hud.on_mouse_move(640.0, 8.0, false));
        assert!(hud.visible);

        // Hovering top strip while grabbed keeps HUD hidden
        hud.on_grab_changed(true);
        assert!(!hud.on_mouse_move(640.0, 4.0, true));
        assert!(!hud.visible);
    }
}
