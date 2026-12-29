//! The game before and after its new settings, in one picture with a line to drag.
use super::{App, look::*};
use crate::views::{self, Pair};
use egui::*;
use std::{sync::mpsc, thread};

#[derive(Default)]
pub struct Compare { key: (String, u32, i64), pair: Option<Pair>, pics: Vec<TextureHandle>, rx: Option<mpsc::Receiver<Vec<ColorImage>>>, at: f32 }

fn open(id: &str, w: u32) -> Option<Vec<ColorImage>> {
    ["before.jpg", "after.jpg"].iter().map(|n| {
        let i = image::load_from_memory(&std::fs::read(views::folder(id).join(n)).ok()?).ok()?;
        let i = if i.width() > w { i.resize(w, u32::MAX, image::imageops::FilterType::Triangle) } else { i }.to_rgba8();
        Some(ColorImage::from_rgba_unmultiplied([i.width() as usize, i.height() as usize], &i))
    }).collect()
}

impl App {
    /// `rev` goes up when a result was saved. Draws nothing while there is no pair for this game.
    pub fn compare(&mut self, ui: &mut Ui, t: &Skin, id: &str, rev: u32) {
        let c = &mut self.views;
        // The disk is looked at when the game or a result changes, not with every picture drawn.
        if c.key.0 != id || c.key.1 != rev {
            let pair = views::load(id);
            let when = pair.as_ref().map_or(0, |p| p.when);
            if c.key.0 != id || c.key.2 != when {
                (c.pics, c.rx, c.at) = (vec![], None, 0.5);
                if pair.is_some() {
                    let (tx, rx) = mpsc::channel();
                    let (id, ctx) = (id.to_string(), ui.ctx().clone());
                    thread::spawn(move || if let Some(p) = open(&id, 1280) { let _ = tx.send(p); ctx.request_repaint(); });
                    c.rx = Some(rx);
                }
            }
            (c.key, c.pair) = ((id.into(), rev, when), pair);
        }
        if let Some(p) = c.rx.as_ref().and_then(|r| r.try_recv().ok()) { c.pics = p.into_iter().enumerate().map(|(i, p)| ui.ctx().load_texture(format!("view{i}"), p, TextureOptions::LINEAR)).collect(); c.rx = None; }
        let (Some(pair), [before, after]) = (&c.pair, &c.pics[..]) else { return };
        t.section(ui, "Before and after", "Drag the line.", |ui| {
            let s = after.resolution_vec2();
            let w = ui.available_width().min(960.0);
            let (r, hit) = ui.allocate_exact_size(vec2(w, w * s.y / s.x.max(1.0)), Sense::click_and_drag());
            if let Some(p) = hit.interact_pointer_pos() { c.at = ((p.x - r.left()) / r.width()).clamp(0.0, 1.0); }
            let hit = hit.on_hover_cursor(CursorIcon::ResizeHorizontal);
            if hit.has_focus() { ui.input(|i| c.at = (c.at + 0.05 * (i.num_presses(Key::ArrowRight) as f32 - i.num_presses(Key::ArrowLeft) as f32)).clamp(0.0, 1.0)); }
            let x = r.left() + r.width() * c.at;
            let p = ui.painter();
            p.image(before.id(), Rect::from_min_max(r.min, pos2(x, r.bottom())), Rect::from_min_max(pos2(0.0, 0.0), pos2(c.at, 1.0)), Color32::WHITE);
            p.image(after.id(), Rect::from_min_max(pos2(x, r.top()), r.max), Rect::from_min_max(pos2(c.at, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
            p.vline(x, r.y_range(), Stroke::new(3.0, Color32::WHITE));
            let tag = |left: bool, name: &str, fps: f32| {
                let g = p.layout_no_wrap(if fps > 0.0 { format!("{name}, {fps:.0} FPS") } else { name.into() }, bold(15.0), Color32::WHITE);
                let b = g.size() + vec2(20.0, 10.0);
                let at = pos2(if left { r.left() + 10.0 } else { r.right() - b.x - 10.0 }, r.bottom() - b.y - 10.0);
                p.rect_filled(Rect::from_min_size(at, b), 6, Color32::from_black_alpha(170));
                p.galley(at + vec2(10.0, 5.0), g, Color32::WHITE);
            };
            tag(true, "Before", pair.fps.0);
            tag(false, "After", pair.fps.1);
            let diff: Vec<String> = pair.after.iter().filter_map(|(n, v)| pair.before.iter().find(|b| b.0 == *n && b.1 != *v).map(|b| format!("{n}: {} to {v}", b.1))).collect();
            if !diff.is_empty() { t.dim(ui, diff.join(", ")); }
            if !pair.same { t.dim(ui, "The two were taken at different places, so only compare how sharp and detailed they are."); }
        });
    }
}
