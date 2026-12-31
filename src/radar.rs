use crate::lan::{Device, Sighting};
use pulse_ui::{self as p, egui::*};
use std::time::{Duration, Instant};

const PC: &str = "\u{e770}";
const SLOTS: [(f32, f32); 6] = [
    (0.19, 0.28),
    (0.81, 0.72),
    (0.81, 0.28),
    (0.19, 0.72),
    (0.5, 0.14),
    (0.5, 0.86),
];

fn slot(bounds: Rect, index: usize) -> Rect {
    let (x, y) = SLOTS[index];
    Rect::from_center_size(
        bounds.lerp_inside(vec2(x, y)),
        vec2((bounds.width() * 0.29).min(116.), 58.),
    )
}

fn color(t: p::Palette, device: &Device) -> Color32 {
    if device.busy {
        t.warning
    } else if device.pin.is_some() {
        t.accent
    } else {
        t.series[1]
    }
}

fn activate(ui: &mut Ui, rect: Rect, key: &str, device: &Device) -> Response {
    let response = ui.interact(
        rect,
        ui.id().with((key, device.addr, device.pin)),
        Sense::click(),
    );
    let label = format!("{}   /   {}", device.name, device.addr);
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), &label));
    response
        .on_hover_text(label)
        .on_hover_cursor(CursorIcon::PointingHand)
}

fn scope(
    ui: &mut Ui,
    t: p::Palette,
    bounds: Rect,
    peers: &[Sighting],
    live: bool,
) -> Option<Device> {
    let paint = ui.painter_at(bounds);
    let center = bounds.center();
    let radius = bounds.height().min(bounds.width()) * 0.47;
    let accent = if live { t.accent } else { t.sub };
    paint.rect_filled(bounds, p::CARD, t.surface);
    for i in (1..=4).rev() {
        let r = radius * i as f32 / 4.;
        paint.circle_filled(center, r, accent.gamma_multiply(0.034));
        paint.circle_stroke(center, r, Stroke::new(1_f32, accent.gamma_multiply(0.22)));
    }
    if live && ui.is_rect_visible(bounds) && !ui.input(|i| i.viewport().minimized == Some(true)) {
        let phase = ui.input(|i| (i.time / 3.).fract() as f32);
        let r = radius * (0.2 + phase * 0.88);
        paint.circle_stroke(
            center,
            r,
            Stroke::new(2_f32, accent.gamma_multiply((1. - phase) * 0.7)),
        );
        ui.ctx().request_repaint_after(Duration::from_millis(42));
    }
    paint.circle_filled(center, 26., accent);
    paint.text(
        center,
        Align2::CENTER_CENTER,
        PC,
        p::symbol(24.),
        t.contrast,
    );
    paint.text(
        center + vec2(0., 36.),
        Align2::CENTER_CENTER,
        "You",
        p::bold(13.),
        t.ink,
    );
    let now = Instant::now();
    let mut picked = None;
    for (i, sighting) in peers.iter().take(SLOTS.len()).enumerate() {
        let device = &sighting.device;
        let target = slot(bounds, i);
        let hit = activate(ui, target, "bubble", device);
        let hover = hit.hovered() || hit.has_focus();
        let tint = color(t, device);
        let age = now.saturating_duration_since(sighting.first).as_secs_f32();
        let progress = (age / 0.35).min(1.);
        let pop = 1. - (1. - progress).powi(3);
        let at = target.center() + vec2(0., -10. + (1. - pop) * 10.);
        let r = (if hover { 20. } else { 18. }) * (0.6 + pop * 0.4);
        paint.circle_filled(at, r + 4., tint.gamma_multiply(0.13));
        paint.circle_filled(at, r, if hover { tint } else { t.panel });
        paint.circle_stroke(at, r, Stroke::new(1.5_f32, tint));
        paint.text(
            at,
            Align2::CENTER_CENTER,
            PC,
            p::symbol(16.),
            if hover { t.contrast } else { tint },
        );
        let tag = Rect::from_min_max(target.left_bottom() - vec2(0., 19.), target.right_bottom());
        paint.rect_filled(tag, 8, t.panel);
        p::text(
            ui,
            tag.shrink2(vec2(5., 0.)),
            &device.name,
            p::bold(12.),
            t.ink,
            Align::Center,
        );
        if hit.clicked() {
            picked = Some(device.clone());
        }
    }
    picked
}

pub fn device_header(ui: &mut Ui, t: p::Palette, device: &Device) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(42.), Sense::hover());
        ui.painter().circle_filled(rect.center(), 21., t.hover);
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            PC,
            p::symbol(19.),
            t.accent,
        );
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.;
            ui.add(Label::new(p::section(&device.name)).truncate())
                .on_hover_text(&device.name);
            ui.label(p::small(t, device.addr.to_string()));
        });
    });
}

fn row(ui: &mut Ui, t: p::Palette, device: &Device, height: f32) -> Response {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let hit = activate(ui, rect, "row", device);
    let hover = hit.hovered() || hit.has_focus();
    let tint = color(t, device);
    let paint = ui.painter();
    paint.rect_filled(rect, p::RADIUS, if hover { t.hover } else { t.surface });
    if hover {
        paint.rect_stroke(
            rect,
            p::RADIUS,
            Stroke::new(1_f32, tint),
            StrokeKind::Inside,
        );
    }
    let icon = rect.left_center() + vec2(26., 0.);
    paint.circle_filled(icon, 16., t.panel);
    paint.text(icon, Align2::CENTER_CENTER, PC, p::symbol(15.), tint);
    let text = Rect::from_min_max(rect.min + vec2(52., 6.), rect.max - vec2(81., 6.));
    let mut top = text;
    top.max.y = text.center().y;
    p::text(ui, top, &device.name, p::bold(15.), t.ink, Align::Min);
    p::text(
        ui,
        top.translate(vec2(0., top.height())),
        &device.addr.ip().to_string(),
        FontId::proportional(13.),
        t.sub,
        Align::Min,
    );
    let state = if device.busy {
        "Busy"
    } else if device.pin.is_some() {
        "Ready"
    } else {
        "Code"
    };
    paint.text(
        rect.right_center() - vec2(26., 0.),
        Align2::RIGHT_CENTER,
        state,
        p::bold(13.),
        tint,
    );
    paint.text(
        rect.right_center() - vec2(13., 0.),
        Align2::CENTER_CENTER,
        "\u{e76c}",
        p::symbol(11.),
        t.sub,
    );
    hit
}

pub fn chooser(ui: &mut Ui, t: p::Palette, peers: &[Sighting], live: bool) -> Option<Device> {
    let height = (ui.ctx().content_rect().height() * 0.4).clamp(232., 306.);
    let width = ui.available_width();
    let mut picked = None;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = p::INSET;
        let (bounds, _) = ui.allocate_exact_size(vec2(width * 0.47, height), Sense::hover());
        picked = scope(ui, t, bounds, peers, live);
        ui.vertical(|ui| {
            ui.set_min_height(height);
            ui.horizontal(|ui| {
                ui.label(p::section("Nearby PCs"));
                p::badge(ui, t, &peers.len().to_string());
            });
            if peers.is_empty() {
                ui.add_space(12.);
                ui.label(if live { "Looking for devices..." } else { "Waiting for a local network" });
                ui.label(p::small(t, "On the other PC, open Relay and turn on Share and receive. Connect both PCs to the same network."));
                ui.label(p::small(t, "If your network blocks discovery, use an invitation instead."));
            } else {
                let remaining = (bounds.bottom() - ui.cursor().top()).max(64.);
                let gap = 6.;
                let rows = if remaining >= 4. * 50. + 3. * gap { 4. } else { 3. };
                let row_height = (remaining + gap) / rows - gap;
                ScrollArea::vertical().id_salt("devices").max_height(remaining)
                    .auto_shrink([false, true]).show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = gap;
                        for sighting in peers {
                            if row(ui, t, &sighting.device, row_height).clicked() {
                                picked = Some(sighting.device.clone());
                            }
                        }
                    });
            }
        });
    });
    picked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clicking_a_bubble_or_its_row_selects_the_same_pinned_pc() {
        let ctx = Context::default();
        let t = p::Palette::new(false, "Relay");
        p::fonts(&ctx);
        t.apply(&ctx, false);
        let peers: Vec<_> = (1u8..=8)
            .map(|i| {
                Sighting::new(
                    Device {
                        name: "Office".into(),
                        addr: format!("192.168.1.{i}:49600").parse().unwrap(),
                        pin: Some([i; 32]),
                        busy: false,
                    },
                    Instant::now(),
                )
            })
            .collect();
        let mut bubble = Pos2::ZERO;
        let mut row_at = Pos2::ZERO;
        let mut frame = |events: Vec<Event>| {
            let mut picked = None;
            let _ = ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(658., 540.))),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    p::body(t).show(ctx, |ui| {
                        let right = ui.max_rect().right();
                        p::panel(ui, t, |ui| {
                            let bounds = Rect::from_min_size(
                                ui.cursor().min,
                                vec2(ui.available_width() * 0.47, 232.),
                            );
                            bubble = slot(bounds, 0).center();
                            row_at = bounds.right_top() + vec2(96., 75.);
                            picked = chooser(ui, t, &peers, true);
                        });
                        assert!(ui.min_rect().right() <= right + 1.);
                    });
                },
            );
            (picked, bubble, row_at)
        };
        let (picked, first, row) = frame(vec![]);
        assert!(picked.is_none());
        for at in [first, row] {
            let click = |pressed| {
                vec![
                    Event::PointerMoved(at),
                    Event::PointerButton {
                        pos: at,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Modifiers::NONE,
                    },
                ]
            };
            assert!(frame(click(true)).0.is_none());
            assert_eq!(frame(click(false)).0.as_ref(), Some(&peers[0].device));
        }
    }

    #[test]
    fn radar_targets_stay_inside_the_card_and_clear_of_other_devices() {
        for size in [vec2(262., 232.), vec2(382., 263.), vec2(720., 306.)] {
            let bounds = Rect::from_min_size(pos2(20., 50.), size);
            let center = Rect::from_center_size(bounds.center() + vec2(0., 9.), vec2(54., 70.));
            for i in 0..SLOTS.len() {
                let target = slot(bounds, i);
                assert!(bounds.contains_rect(target));
                assert!(!target.intersects(center));
                assert!((0..i).all(|j| !target.intersects(slot(bounds, j))));
            }
        }
    }
}
