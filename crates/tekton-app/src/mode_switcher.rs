//! Przełącznik Trybu i Widoku: rozwijana lista na klik + natychmiastowe przewijanie kółkiem myszy.

use std::time::{Duration, Instant};

use egui::{
    Align2, Color32, CornerRadius, FontId, Id, Key, Order, Rect, Sense, Stroke, StrokeKind, pos2,
    vec2,
};

use crate::theme::*;
use crate::ui_kit::{self, Icon, draw_icon};

// Kolory z makiety `Przełącznik trybu.html`
const SW_BG: Color32 = Color32::from_rgb(20, 21, 24); // #141518
const SW_LINE: Color32 = Color32::from_rgb(51, 54, 60); // #33363c
const SW_ACC: Color32 = Color32::from_rgb(31, 168, 201); // #1fa8c9
const SW_ACC_BG: Color32 = Color32::from_rgb(15, 48, 64); // #0f3040
const SW_ACC_LN: Color32 = Color32::from_rgb(27, 111, 136); // #1b6f88
const SW_ACC_HI: Color32 = Color32::from_rgb(127, 211, 232); // #7fd3e8
const SW_POP_BG: Color32 = Color32::from_rgb(22, 24, 28); // #16181c
const SW_POP_HOV: Color32 = Color32::from_rgb(29, 32, 38); // #1d2026

pub const MODE_BTN_W: f32 = 214.0;
pub const VIEW_BTN_W: f32 = 196.0;
pub const SW_BTN_H: f32 = 30.0;
const POPUP_GAP: f32 = 6.0;
const ROW_H: f32 = 27.0;

pub const MODE_NAMES: [&str; 3] = ["Formatki", "Wiertarka", "Nesting & CIX"];
pub const MODE_ICONS: [Icon; 3] = [Icon::Csv, Icon::Drill, Icon::Nest];

pub fn view_names_for_mode(mode_idx: usize) -> &'static [&'static str] {
    match mode_idx {
        0 => &["Lista formatek"],
        1 => &["Widok SCX", "Podgląd DXF"],
        2 => &["Układanie", "Rozkrój CIX"],
        _ => &["Lista formatek"],
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwitchKind {
    Mode,
    View,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct MouseFlash {
    pub left_until: Option<Instant>,
    pub wheel_until: Option<Instant>,
}

impl MouseFlash {
    fn earliest_expiry(&self, now: Instant) -> Option<Instant> {
        [self.left_until, self.wheel_until]
            .into_iter()
            .flatten()
            .filter(|&t| t > now)
            .min()
    }
}

/// Wynik klatki przełącznika — informuje `NanxingStudioApp`, czy należy zmienić tryb lub widok.
#[derive(Debug, Clone, Copy, Default)]
pub struct SwitcherOutput {
    pub committed_mode: Option<usize>,
    pub committed_view: Option<(usize, usize)>,
}

#[derive(Debug, Clone)]
pub struct SwitcherConfig {
    pub scroll_threshold: f32,
    pub mouse_flash_ms: u64,
    pub show_tooltip: bool,
}

impl Default for SwitcherConfig {
    fn default() -> Self {
        Self {
            scroll_threshold: 20.0,
            mouse_flash_ms: 160,
            show_tooltip: true,
        }
    }
}

pub struct ModeViewSwitcher {
    pub mode_cur: usize,
    pub view_cur: [usize; 3],
    pub open_popup: Option<SwitchKind>,
    mode_flash: MouseFlash,
    view_flash: MouseFlash,
    scroll_accum_mode: f32,
    scroll_accum_view: f32,
    last_mode_rect: Rect,
    last_view_rect: Rect,
}

impl Default for ModeViewSwitcher {
    fn default() -> Self {
        Self {
            mode_cur: 0,
            view_cur: [0, 0, 0],
            open_popup: None,
            mode_flash: MouseFlash::default(),
            view_flash: MouseFlash::default(),
            scroll_accum_mode: 0.0,
            scroll_accum_view: 0.0,
            last_mode_rect: Rect::NOTHING,
            last_view_rect: Rect::NOTHING,
        }
    }
}

impl ModeViewSwitcher {
    /// Synchronizuje aktywny tryb (gdy zmieniony spoza przełącznika, np. przez menu lub F8).
    pub fn sync_mode(&mut self, mode_idx: usize) {
        if mode_idx < 3 {
            self.mode_cur = mode_idx;
        }
    }

    /// Synchronizuje aktywny widok dla danego trybu (gdy zmieniony spoza przełącznika).
    pub fn sync_view(&mut self, mode_idx: usize, view_idx: usize) {
        if mode_idx < 3 && view_idx < view_names_for_mode(mode_idx).len() {
            self.view_cur[mode_idx] = view_idx;
        }
    }

    /// Zamyka otwartą listę bez zmiany trybu/widoku.
    pub fn cancel(&mut self) {
        self.open_popup = None;
    }

    /// Zwraca `true`, jeśli lista wyboru jest aktualnie otwarta.
    pub fn is_open(&self) -> bool {
        self.open_popup.is_some()
    }

    fn count_for(&self, sw: SwitchKind) -> usize {
        match sw {
            SwitchKind::Mode => MODE_NAMES.len(),
            SwitchKind::View => view_names_for_mode(self.mode_cur).len(),
        }
    }

    fn cur_for(&self, sw: SwitchKind) -> usize {
        match sw {
            SwitchKind::Mode => self.mode_cur,
            SwitchKind::View => self.view_cur[self.mode_cur],
        }
    }

    fn flash_mut(&mut self, sw: SwitchKind) -> &mut MouseFlash {
        match sw {
            SwitchKind::Mode => &mut self.mode_flash,
            SwitchKind::View => &mut self.view_flash,
        }
    }

    fn flash_of(&self, sw: SwitchKind) -> MouseFlash {
        match sw {
            SwitchKind::Mode => self.mode_flash,
            SwitchKind::View => self.view_flash,
        }
    }

    fn apply_selection(&mut self, sw: SwitchKind, idx: usize, out: &mut SwitcherOutput) {
        match sw {
            SwitchKind::Mode => {
                if idx < MODE_NAMES.len() && idx != self.mode_cur {
                    self.mode_cur = idx;
                    out.committed_mode = Some(idx);
                    out.committed_view = Some((idx, self.view_cur[idx]));
                }
            }
            SwitchKind::View => {
                let m = self.mode_cur;
                if idx < view_names_for_mode(m).len() && idx != self.view_cur[m] {
                    self.view_cur[m] = idx;
                    out.committed_view = Some((m, idx));
                }
            }
        }
    }

    /// Obsługuje skróty klawiszowe (`Esc`, `Ctrl+1/2/3`), rysuje oba przyciski
    /// (w `right_to_left`: najpierw WIDOK, potem TRYB -> wizualnie `[TRYB] [WIDOK]`)
    /// oraz rozwijaną listę pod aktywnym przyciskiem.
    pub fn show_in_rtl_toolbar(
        &mut self,
        ui: &mut egui::Ui,
        cfg: &SwitcherConfig,
    ) -> SwitcherOutput {
        let ctx = ui.ctx().clone();
        let now = Instant::now();
        let flash_dur = Duration::from_millis(cfg.mouse_flash_ms.min(400));
        let mut out = SwitcherOutput::default();

        // 1. Klawiatura: Ctrl+1/2/3 (zmiana trybu wprost) oraz Esc (zamknięcie listy)
        // UWAGA: `wants_keyboard_input()` MUSI być wywołane POZA `ctx.input(...)` (w egui 0.31 zagnieżdżenie powoduje deadlock!).
        let wants_kb = ctx.wants_keyboard_input();
        let (ctrl_digit, esc_pressed) = ctx.input(|i| {
            let ctrl = i.modifiers.ctrl && !i.modifiers.alt && !i.modifiers.shift;
            let cd = if ctrl && !wants_kb {
                if i.key_pressed(Key::Num1) {
                    Some(0usize)
                } else if i.key_pressed(Key::Num2) {
                    Some(1usize)
                } else if i.key_pressed(Key::Num3) {
                    Some(2usize)
                } else {
                    None
                }
            } else {
                None
            };
            let esc = self.open_popup.is_some() && i.key_pressed(Key::Escape);
            (cd, esc)
        });

        if let Some(m_idx) = ctrl_digit {
            self.open_popup = None;
            self.apply_selection(SwitchKind::Mode, m_idx, &mut out);
        } else if esc_pressed {
            self.open_popup = None;
        }

        // 2. Repaint dla wygaszenia flasha ikony myszy
        for fl in [self.mode_flash, self.view_flash] {
            if let Some(exp) = fl.earliest_expiry(now) {
                ctx.request_repaint_after(exp.saturating_duration_since(now));
            }
        }

        // 3. Rysowanie przycisków w layout right_to_left:
        //    Najpierw WIDOK (skrajnie po prawej), potem TRYB -> wizualnie [TRYB] [WIDOK].
        let view_rect = self.draw_switch_button(ui, SwitchKind::View, VIEW_BTN_W, cfg, flash_dur, &mut out);
        self.last_view_rect = view_rect;
        let mode_rect = self.draw_switch_button(ui, SwitchKind::Mode, MODE_BTN_W, cfg, flash_dur, &mut out);
        self.last_mode_rect = mode_rect;

        // 4. Rozwijana lista pod przyciskiem (gdy otwarta)
        if let Some(open_sw) = self.open_popup {
            let anchor_rect = match open_sw {
                SwitchKind::Mode => self.last_mode_rect,
                SwitchKind::View => self.last_view_rect,
            };
            if anchor_rect.is_positive() && self.count_for(open_sw) >= 2 {
                self.draw_popup(&ctx, open_sw, anchor_rect, &mut out);
            } else {
                self.open_popup = None;
            }
        }

        out
    }

    fn draw_switch_button(
        &mut self,
        ui: &mut egui::Ui,
        sw: SwitchKind,
        width: f32,
        cfg: &SwitcherConfig,
        flash_dur: Duration,
        out: &mut SwitcherOutput,
    ) -> Rect {
        let count = self.count_for(sw);
        let disabled = count < 2;

        let sense = if disabled {
            Sense::hover()
        } else {
            Sense::click()
        };
        let (rect, resp) = ui.allocate_exact_size(vec2(width, SW_BTN_H), sense);
        let hovered = resp.hovered() && !disabled;
        let now = Instant::now();

        // Obsługa zdarzeń (gdy n >= 2)
        if !disabled {
            // LPM: rozwija / zwija listę pod przyciskiem
            if resp.clicked() {
                if !flash_dur.is_zero() {
                    self.flash_mut(sw).left_until = Some(now + flash_dur);
                }
                if self.open_popup == Some(sw) {
                    self.open_popup = None;
                } else {
                    self.open_popup = Some(sw);
                }
            }
            // Kółko myszy nad przyciskiem: natychmiastowe przełączenie w górę/dół
            if hovered {
                let raw_dy = ui.ctx().input(|i| i.raw_scroll_delta.y);
                if raw_dy.abs() > 0.01 {
                    let acc = match sw {
                        SwitchKind::Mode => &mut self.scroll_accum_mode,
                        SwitchKind::View => &mut self.scroll_accum_view,
                    };
                    *acc += raw_dy;
                    let thresh = cfg.scroll_threshold.clamp(5.0, 120.0);
                    if acc.abs() >= thresh {
                        let dir: isize = if *acc < 0.0 { 1 } else { -1 };
                        *acc = 0.0;
                        if !flash_dur.is_zero() {
                            self.flash_mut(sw).wheel_until = Some(now + flash_dur);
                        }
                        let cur_now = self.cur_for(sw);
                        let next_idx = (cur_now as isize + dir).rem_euclid(count as isize) as usize;
                        self.open_popup = None;
                        self.apply_selection(sw, next_idx, out);
                    }
                }
            } else {
                match sw {
                    SwitchKind::Mode => self.scroll_accum_mode = 0.0,
                    SwitchKind::View => self.scroll_accum_view = 0.0,
                }
            }
        }

        let is_open = self.open_popup == Some(sw);
        let cur = self.cur_for(sw);
        let count = self.count_for(sw);
        let disabled = count < 2;

        if hovered {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            ui_kit::set_hint(ui.ctx(), "Klik = rozwiń listę · kółko = przełączaj");
            if cfg.show_tooltip && self.open_popup.is_none() {
                self.draw_hover_tooltip(ui.ctx(), rect, sw);
            }
        } else if resp.hovered() && disabled {
            ui_kit::set_hint(ui.ctx(), "Ten tryb ma jeden widok");
        }

        // Malowanie przycisku
        if ui.is_rect_visible(rect) {
            let p = ui.painter_at(rect);
            let alpha = if disabled { 0.45 } else { 1.0 };

            let (bg, border, fg, ico_col, num_col) = if is_open {
                (SW_ACC_BG, SW_ACC, Color32::WHITE, SW_ACC_HI, SW_ACC_HI)
            } else if hovered {
                (SW_ACC_BG, SW_ACC_LN, Color32::WHITE, SW_ACC_HI, SW_ACC_HI)
            } else {
                (
                    SW_BG,
                    SW_LINE,
                    if disabled { TX_3 } else { TX },
                    TX_2,
                    TX_3,
                )
            };

            let cr = CornerRadius::same(3);
            p.rect_filled(rect, cr, ui_kit::with_alpha(bg, alpha));
            p.rect_stroke(
                rect,
                cr,
                Stroke::new(1.0_f32, ui_kit::with_alpha(border, alpha)),
                StrokeKind::Inside,
            );
            if is_open {
                p.rect_stroke(
                    rect.shrink(1.0_f32),
                    cr,
                    Stroke::new(1.0_f32, SW_ACC_LN),
                    StrokeKind::Inside,
                );
            }

            let cy = rect.center().y;
            let mut x = rect.left() + 10.0;

            let ico = match sw {
                SwitchKind::Mode => MODE_ICONS[self.mode_cur.min(2)],
                SwitchKind::View => Icon::Eye,
            };
            let ico_rect = Rect::from_center_size(pos2(x + 7.0, cy), vec2(14.0, 14.0));
            draw_icon(&p, ico, ico_rect, ui_kit::with_alpha(ico_col, alpha));
            x += 22.0;

            if disabled {
                p.text(
                    pos2(x, cy),
                    Align2::LEFT_CENTER,
                    "Jeden widok",
                    FontId::proportional(FS_MD),
                    ui_kit::with_alpha(TX_3, 0.85),
                );
            } else {
                let mouse_w = 12.0_f32;
                let mouse_right = rect.right() - 9.0;
                let mouse_rect = Rect::from_center_size(
                    pos2(mouse_right - mouse_w * 0.5, cy),
                    vec2(mouse_w, 16.0),
                );
                let fl = self.flash_of(sw);
                draw_mouse_icon(
                    &p,
                    mouse_rect,
                    if hovered || is_open { SW_ACC_HI } else { TX_3 },
                    fl.left_until.is_some_and(|t| now < t),
                    fl.wheel_until.is_some_and(|t| now < t),
                );

                // Kropki pozycji (pips)
                let pip_gap = 4.0_f32;
                let pips_w: f32 = (0..count)
                    .map(|i| if i == cur { 13.0 } else { 5.0 })
                    .sum::<f32>()
                    + (count.saturating_sub(1) as f32) * pip_gap;
                let mut px = mouse_rect.left() - 9.0 - pips_w;
                for i in 0..count {
                    let is_on = i == cur;
                    let pw = if is_on { 13.0 } else { 5.0 };
                    let pr = Rect::from_center_size(pos2(px + pw * 0.5, cy), vec2(pw, 5.0));
                    let col = if is_on {
                        SW_ACC
                    } else {
                        Color32::from_rgba_unmultiplied(255, 255, 255, 52)
                    };
                    p.rect_filled(pr, CornerRadius::same(2), col);
                    px += pw + pip_gap;
                }

                // Środek: numer (dla trybu pogrubiony mono) + nazwa
                let label_right = mouse_rect.left() - 9.0 - pips_w - 8.0;
                let text_clip = Rect::from_min_max(
                    pos2(x, rect.top()),
                    pos2(label_right.max(x), rect.bottom()),
                );
                let tp = ui.painter_at(text_clip);
                let mut tx = x;
                if sw == SwitchKind::Mode {
                    let num_s = format!("{}", cur + 1);
                    let num_galley = tp.layout_no_wrap(num_s, FontId::monospace(11.5), num_col);
                    let ng_w = num_galley.size().x;
                    let ng_pos = pos2(tx, cy - num_galley.size().y * 0.5);
                    tp.galley(ng_pos, num_galley.clone(), num_col);
                    tp.galley(ng_pos + vec2(0.5, 0.0), num_galley, num_col);
                    tx += ng_w + 7.0;
                }
                let name = match sw {
                    SwitchKind::Mode => MODE_NAMES[cur.min(2)],
                    SwitchKind::View => view_names_for_mode(self.mode_cur)[cur],
                };
                tp.text(
                    pos2(tx, cy),
                    Align2::LEFT_CENTER,
                    name,
                    FontId::proportional(FS_MD),
                    fg,
                );
            }
        }

        rect
    }

    fn draw_popup(
        &mut self,
        ctx: &egui::Context,
        sw: SwitchKind,
        anchor: Rect,
        out: &mut SwitcherOutput,
    ) {
        let count = self.count_for(sw);
        let cur = self.cur_for(sw);
        let pop_w = anchor.width();
        let pad = 3.0_f32;
        let pop_h = pad * 2.0 + (count as f32) * ROW_H;
        let pop_pos = pos2(anchor.left(), anchor.bottom() + POPUP_GAP);

        let mut clicked_row: Option<usize> = None;

        let area_resp = egui::Area::new(Id::new("nx_mode_view_switcher_popup"))
            .order(Order::Foreground)
            .fixed_pos(pop_pos)
            .show(ctx, |ui| {
                let (pop_rect, _) = ui.allocate_exact_size(vec2(pop_w, pop_h), Sense::hover());
                let p = ui.painter_at(pop_rect);
                let cr = CornerRadius::same(4);
                p.rect_filled(pop_rect, cr, SW_POP_BG);
                p.rect_stroke(pop_rect, cr, Stroke::new(1.0_f32, SW_LINE), StrokeKind::Inside);

                let inner_l = pop_rect.left() + pad;
                let inner_w = pop_rect.width() - pad * 2.0;
                let mut y = pop_rect.top() + pad;

                for i in 0..count {
                    let row_r = Rect::from_min_size(pos2(inner_l, y), vec2(inner_w, ROW_H));
                    let r_resp = ui.interact(
                        row_r,
                        Id::new(("nx_sw_row", sw as u8, i)),
                        Sense::click(),
                    );
                    let is_cur = i == cur;
                    let is_hov = r_resp.hovered();

                    if is_hov {
                        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if r_resp.clicked() {
                        clicked_row = Some(i);
                    }

                    let row_cr = CornerRadius::same(3);
                    if is_hov {
                        p.rect_filled(row_r, row_cr, SW_ACC_BG);
                        p.rect_stroke(
                            row_r,
                            row_cr,
                            Stroke::new(1.0_f32, SW_ACC_LN),
                            StrokeKind::Inside,
                        );
                    } else if is_cur {
                        p.rect_filled(row_r, row_cr, SW_POP_HOV);
                    }

                    let cy = row_r.center().y;
                    let num_col = if is_hov || is_cur { SW_ACC_HI } else { TX_3 };
                    let name_col = if is_hov {
                        Color32::WHITE
                    } else if is_cur {
                        TX
                    } else {
                        TX_2
                    };

                    let num_txt = if sw == SwitchKind::Mode {
                        format!("{}", i + 1)
                    } else {
                        "·".to_string()
                    };
                    p.text(
                        pos2(row_r.left() + 10.0, cy),
                        Align2::LEFT_CENTER,
                        num_txt,
                        FontId::monospace(11.0),
                        num_col,
                    );

                    let name = match sw {
                        SwitchKind::Mode => MODE_NAMES[i.min(2)],
                        SwitchKind::View => view_names_for_mode(self.mode_cur)[i],
                    };
                    p.text(
                        pos2(row_r.left() + 26.0, cy),
                        Align2::LEFT_CENTER,
                        name,
                        FontId::proportional(FS_MD),
                        name_col,
                    );

                    if is_cur {
                        p.text(
                            pos2(row_r.right() - 10.0, cy),
                            Align2::RIGHT_CENTER,
                            "teraz",
                            FontId::monospace(10.5),
                            if is_hov { SW_ACC_HI } else { TX_3 },
                        );
                    }

                    y += ROW_H;
                }
            });

        if let Some(row_idx) = clicked_row {
            self.open_popup = None;
            self.apply_selection(sw, row_idx, out);
            return;
        }

        // Klik poza listą i przyciskiem zamyka popup
        if ctx.input(|i| i.pointer.any_pressed()) {
            if let Some(ptr) = ctx.input(|i| i.pointer.interact_pos()) {
                let pop_rect = area_resp.response.rect;
                if !pop_rect.contains(ptr) && !anchor.contains(ptr) {
                    self.open_popup = None;
                }
            }
        }
    }

    fn draw_hover_tooltip(&self, ctx: &egui::Context, anchor: Rect, sw: SwitchKind) {
        if self.count_for(sw) < 2 {
            return;
        }
        let text = "Klik = rozwiń listę · kółko = przełączaj";
        let font = FontId::proportional(11.5);
        let screen = ctx.screen_rect();
        egui::Area::new(Id::new(("nx_sw_tooltip", sw as u8)))
            .order(Order::Tooltip)
            .interactable(false)
            .fixed_pos(pos2(
                (anchor.right() - 250.0)
                    .clamp(screen.left() + 8.0, (screen.right() - 258.0).max(8.0)),
                anchor.bottom() + 6.0,
            ))
            .show(ctx, |ui| {
                let galley = ui.painter().layout_no_wrap(text.to_string(), font, TX_2);
                let size = galley.size() + vec2(18.0, 12.0);
                let (r, _) = ui.allocate_exact_size(size, Sense::hover());
                let p = ui.painter_at(r);
                p.rect_filled(r, CornerRadius::same(4), SW_POP_BG);
                p.rect_stroke(r, CornerRadius::same(4), Stroke::new(1.0_f32, SW_LINE), StrokeKind::Inside);
                p.galley(r.min + vec2(9.0, 6.0), galley, TX_2);
            });
    }
}

/// Wektorowa ikona myszy (12×16 px) z podświetlaniem LPM i rolki.
fn draw_mouse_icon(
    p: &egui::Painter,
    r: Rect,
    stroke_col: Color32,
    hit_left: bool,
    hit_wheel: bool,
) {
    let cx = r.center().x;
    let mid_y = r.top() + r.height() * 0.38;

    if hit_left {
        let lr = Rect::from_min_max(pos2(r.left() + 1.0, r.top() + 1.0), pos2(cx, mid_y));
        p.rect_filled(
            lr,
            CornerRadius {
                nw: 4,
                ne: 0,
                sw: 0,
                se: 0,
            },
            SW_ACC,
        );
    }

    let st = Stroke::new(1.15_f32, stroke_col);
    p.rect_stroke(r.shrink(0.5), CornerRadius::same(5), st, StrokeKind::Inside);
    p.line_segment([pos2(r.left() + 1.0, mid_y), pos2(r.right() - 1.0, mid_y)], st);
    p.line_segment([pos2(cx, r.top() + 1.0), pos2(cx, mid_y)], st);

    let wr = Rect::from_center_size(pos2(cx, r.top() + r.height() * 0.25), vec2(2.4, 3.6));
    p.rect_filled(wr, CornerRadius::same(1), if hit_wheel { SW_ACC } else { stroke_col });
}
