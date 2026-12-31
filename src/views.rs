use crate::{Relay, Stage, Update, batch::Item, lan, radar, resume, transfer};
use pulse_ui::{self as p, egui::*, native};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
fn code(ui: &mut Ui, t: p::Palette, value: &str) {
    ui.add(
        Label::new(
            RichText::new(value)
                .font(FontId::monospace(24.))
                .color(t.accent),
        )
        .selectable(true),
    );
}
fn comparison(ui: &mut Ui, t: p::Palette, compare: &str, expires: Instant) {
    ui.horizontal(|ui| {
        code(ui, t, compare);
        let seconds = expires
            .saturating_duration_since(Instant::now())
            .as_millis()
            .div_ceil(1000);
        ui.label(p::small(
            t,
            format!("Expires in {}:{:02}", seconds / 60, seconds % 60),
        ));
    });
    ui.ctx().request_repaint_after(Duration::from_secs(1));
}

pub fn offer_list<'a>(
    ui: &mut Ui,
    t: p::Palette,
    count: usize,
    rows: f32,
    item_at: impl Fn(usize) -> &'a Item,
) {
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = p::UNIT;
        let height = rows * (p::ROW + p::UNIT) - p::UNIT;
        ScrollArea::vertical()
            .max_height(height)
            .show_rows(ui, p::ROW, count, |ui, range| {
                for i in range {
                    let item = item_at(i);
                    let name = item.name();
                    p::row(
                        ui,
                        t,
                        &[
                            (&name, 0.74, Align::Min),
                            (&p::bytes(item.bytes), 0.26, Align::Max),
                        ],
                        false,
                        false,
                    )
                    .on_hover_text(name);
                }
            });
    });
}

impl Relay {
    pub fn sender(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        ScrollArea::vertical().id_salt("send").show(ui, |ui| {
            p::panel(ui, t, |ui| {
                let live = self.radar.networks > 0 && self.radar.issue.is_none();
                if let Some(device) = radar::chooser(ui, t, self.radar.roster.devices(), live) {
                    if device.busy {
                        self.shell
                            .notice("This PC is busy. Choose it when it is ready.");
                    } else {
                        self.review(Some(device));
                    }
                }
                ui.separator();
                ui.horizontal(|ui| {
                    if self.sharing {
                        let status = if self.radar.visible == 0 {
                            "Not visible"
                        } else {
                            "Visible"
                        };
                        p::badge(ui, t, status);
                        ui.add(Label::new(p::small(t, &self.device_name)).truncate());
                        if ui.button("Stop sharing").clicked() {
                            self.hide();
                        }
                    } else if !self.service.primary() {
                        ui.label(p::small(
                            t,
                            "Use the first Relay window for nearby sharing.",
                        ));
                    } else {
                        if ui.button("Share and receive").clicked() {
                            self.page = 1;
                        }
                        ui.label(p::small(t, "You can send while hidden."));
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("Use invitation").clicked() {
                            self.review(None);
                        }
                    });
                });
                if let Some(issue) = &self.radar.issue {
                    ui.colored_label(t.warning, issue);
                }
            });
            self.queue(ui);
        });
    }
    fn queue(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        if self.files.is_empty() {
            let title = "Drop files and folders here";
            let hint = "Add files or choose a nearby PC first. Nothing is sent until you confirm.";
            if ui.ctx().content_rect().height() < 620. {
                p::panel(ui, t, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("\u{e8b7}")
                                .font(p::symbol(32.))
                                .color(t.accent),
                        );
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = p::UNIT;
                            ui.label(p::section(title));
                            ui.label(p::small(t, hint));
                        });
                    });
                });
            } else {
                p::empty(ui, t, "\u{e8b7}", title, hint);
            }
            return;
        }
        ui.horizontal(|ui| {
            ui.label(p::section("Send queue"));
            p::badge(
                ui,
                t,
                &format!(
                    "{} files   /   {}",
                    self.files.len(),
                    p::bytes(self.queue_size)
                ),
            );
            if ui.button("Clear queue").clicked() {
                self.files = Arc::default();
                self.queue_size = 0;
            }
        });
        let mut remove = None;
        ui.spacing_mut().item_spacing.y = p::UNIT;
        p::row(
            ui,
            t,
            &[
                ("File", 0.62, Align::Min),
                ("Size", 0.2, Align::Max),
                ("Queue", 0.18, Align::Max),
            ],
            true,
            false,
        );
        ScrollArea::vertical()
            .id_salt("queue")
            .max_height((ui.ctx().content_rect().height() - 520.).max(142.))
            .show_rows(ui, p::ROW, self.files.len(), |ui, range| {
                for i in range {
                    let file = &self.files[i];
                    let r = p::row(
                        ui,
                        t,
                        &[
                            (&file.item.name(), 0.62, Align::Min),
                            (&p::bytes(file.item.bytes), 0.2, Align::Max),
                            ("Remove", 0.18, Align::Max),
                        ],
                        false,
                        false,
                    );
                    if r.clicked()
                        && r.interact_pointer_pos()
                            .is_some_and(|pos| pos.x > r.rect.right() - r.rect.width() * 0.18)
                    {
                        remove = Some(i);
                    }
                    r.context_menu(|ui| {
                        if ui.button("Remove from queue").clicked() {
                            remove = Some(i);
                            ui.close();
                        }
                        if ui.button("Show in Explorer").clicked() {
                            if let Err(e) = native::reveal(&file.path) {
                                self.shell.notice(e.to_string());
                            }
                            ui.close();
                        }
                    });
                    r.on_hover_text(file.path.display().to_string());
                }
            });
        if let Some(i) = remove {
            self.queue_size -= Arc::make_mut(&mut self.files).remove(i).item.bytes;
        }
    }
    pub fn receiver(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        ScrollArea::vertical().show(ui, |ui| {
            p::panel(ui, t, |ui| {
                ui.horizontal(|ui| {
                    ui.label(p::section("Share and receive"));
                    p::badge(ui, t, if !self.sharing { "Hidden" } else if self.radar.visible > 0 { "Visible" } else { "Waiting for network" });
                });
                ui.label(p::small(t, "Stay available while Relay is open, including after a restart. Nearby PCs see your name on connected local networks. You approve every offer."));
                if self.paused {
                    ui.horizontal_wrapped(|ui| {
                        ui.colored_label(t.warning, "Saved settings unavailable. Choose a folder or forget them.");
                        if ui.button("Forget settings").clicked() {
                            self.hide();
                        }
                    });
                }
                ui.horizontal(|ui| {
                    ui.label("Device name");
                    ui.add_enabled(!self.sharing, TextEdit::singleline(&mut self.device_name)
                        .char_limit(lan::MAX_NAME).desired_width(264.).hint_text("Name shown on other PCs"));
                });
                ui.horizontal(|ui| {
                    if ui.add_enabled(!self.sharing, Button::new("Choose folder")).clicked()
                        && let Some(dest) = rfd::FileDialog::new().pick_folder()
                    {
                        self.dest = Some(dest);
                    }
                    let name = self.dest.as_ref().map_or_else(
                        || "No folder selected".to_owned(),
                        |path| path.display().to_string(),
                    );
                    ui.add(Label::new(&name).truncate()).on_hover_text(name);
                });
                ui.label(p::small(t, "Each transfer is saved in a new folder. Existing files are never replaced."));
                ui.horizontal_wrapped(|ui| {
                    ui.add_enabled(!self.sharing, Checkbox::new(&mut self.keep_progress, "Keep and resume interrupted transfers"));
                    if let Some(dest) = &self.dest
                        && ui.button("Open resume folder").clicked()
                        && let Err(e) = resume::folder(dest)
                            .and_then(|path| Ok(native::reveal(&path)?))
                    {
                        self.shell.notice(e.to_string());
                    }
                });
                if self.keep_progress {
                    ui.label(p::small(t, "Saves unencrypted blocks in .relay-resume-v1 here. Allow up to twice the transfer size. Retry with this folder and fresh approval. This setting resets on exit."));
                }
                ui.horizontal_wrapped(|ui| {
                    if self.sharing {
                        if ui.button("Stop sharing").clicked() {
                            self.hide();
                        }
                        ui.label(p::small(t, "Stop to change your details or forget the saved settings."));
                    } else if !self.service.primary() {
                        ui.label(p::small(t, "Nearby sharing is unavailable in this window. Use a one-time invitation below."));
                    } else if ui.add_enabled_ui(self.dest.is_some(), |ui| p::primary(ui, t, "Share and receive")).inner.clicked() {
                        match self.enable_sharing() {
                            Ok(()) => self.page = 0,
                            Err(e) => self.failure = Some(format!("{e:#}")),
                        }
                    } else {
                        ui.label(p::small(t, "Remembers this name and folder on this PC."));
                    }
                });
                if let Some(issue) = &self.radar.issue {
                    ui.colored_label(t.warning, issue);
                }
            });
            p::panel(ui, t, |ui| {
                ui.label(p::section("One-time invitation"));
                ui.label(p::small(t, "For older versions or networks that block discovery. Only this adapter listens for the invitation."));
                ui.horizontal(|ui| {
                    ComboBox::from_id_salt("local")
                        .selected_text(self.ip.to_string())
                        .show_ui(ui, |ui| {
                            for &ip in &self.ips {
                                ui.selectable_value(&mut self.ip, ip, ip.to_string());
                            }
                        });
                    ui.label(if self.ip.is_loopback() { "This PC only" } else { "Local IPv4 address" });
                });
                ui.add_enabled_ui(!self.ip.is_loopback(), |ui| {
                    ui.checkbox(&mut self.announce_invite, "Announce this invitation to nearby Relay users")
                });
                ui.label(p::small(t, "The invitation expires after five minutes or one connection. The code stays private."));
                if ui.add_enabled_ui(self.dest.is_some(), |ui| p::primary(ui, t, "Create invitation")).inner.clicked() {
                    let dest = self.dest.clone().unwrap();
                    let (ip, announce, resume) = (self.ip, self.announce_invite, self.keep_progress);
                    self.run(ui.ctx(), "Preparing a single-use invitation", move |link| {
                        transfer::receive(&link, ip, announce, &dest, resume).map(Update::Done)
                    });
                }
            });
        });
    }
    pub fn status(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        let job = self.job.as_ref().unwrap();
        p::header(ui, "Transfer", |ui| {
            if ui.button("Cancel").clicked() {
                job.control.stop();
            }
            p::badge(ui, t, "Local network");
        });
        match &job.stage {
            Stage::Working(message) => p::panel(ui, t, |ui| {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(message);
                });
            }),
            Stage::Listening {
                endpoint,
                code: value,
                nearby,
                expires,
            } => p::panel(ui, t, |ui| {
                ui.label(p::section("Ready for one sender"));
                ui.label("On the other PC, choose Send > Use invitation and enter these details.");
                code(ui, t, &endpoint.to_string());
                code(ui, t, value);
                let seconds = expires.saturating_duration_since(Instant::now()).as_secs();
                ui.label(p::small(
                    t,
                    format!(
                        "Expires in {}:{:02}   /   {}",
                        seconds / 60,
                        seconds % 60,
                        if *nearby {
                            "Nearby discovery on"
                        } else {
                            "Manual address"
                        }
                    ),
                ));
                ui.ctx().request_repaint_after(Duration::from_secs(1));
            }),
            Stage::Comparing {
                peer,
                name,
                compare,
                sending,
                expires,
            } => {
                if Instant::now() >= *expires {
                    job.control.stop();
                    return;
                }
                let modal = Modal::new("compare".into()).frame(p::card(t)).show(ui.ctx(), |ui| {
                    ui.set_width(440.);
                    ui.label(p::section(if *sending { "Check both screens" } else { "Nearby sharing request" }));
                    ui.label(format!("{name}   /   {}", peer.ip()));
                    comparison(ui, t, compare, *expires);
                    if *sending {
                        ui.label("Only continue if the other PC shows this same code. It will then see the file names and sizes for review.");
                        ui.horizontal(|ui| {
                            if p::primary(ui, t, "Codes match - send offer").clicked() {
                                job.control.decide(true);
                            }
                            if ui.button("Cancel").clicked() {
                                job.control.stop();
                            }
                        });
                    } else {
                        ui.label("Check this code with the sender. Once they confirm, you can review and accept or decline the files.");
                        if ui.button("Decline request").clicked() {
                            job.control.stop();
                        }
                    }
                });
                if modal.should_close() {
                    job.control.stop();
                }
            }
            Stage::Waiting { compare, resumable } => p::panel(ui, t, |ui| {
                ui.label(p::section("Waiting for approval"));
                ui.label("Check that this number matches the Receive screen. Only names and sizes have been shared.");
                code(ui, t, compare);
                ui.label(p::small(
                    t,
                    if *resumable {
                        "Resume enabled. Matching blocks will be checked after approval."
                    } else {
                        "Starting fresh. Resume is off or unavailable on one PC."
                    },
                ));
            }),
            Stage::Approval {
                peer,
                name,
                items,
                total,
                compare,
                resumable,
                expires,
            } => {
                let modal = Modal::new("approval".into())
                    .frame(p::card(t))
                    .show(ui.ctx(), |ui| {
                        ui.set_width(520.);
                        ui.label(p::section(format!(
                            "Receive {} files   /   {}",
                            items.len(),
                            p::bytes(*total)
                        )));
                        ui.add(
                            Label::new(format!(
                                "From {}   /   {}",
                                name.as_deref().unwrap_or("Sender"),
                                peer.ip()
                            ))
                            .truncate(),
                        );
                        comparison(ui, t, compare, *expires);
                        ui.label(
                            "Accept only if the sender shows this code and you expect these files.",
                        );
                        let rows = ((ui.ctx().content_rect().height() - 346.) / (p::ROW + p::UNIT))
                            .floor()
                            .clamp(2., 6.);
                        offer_list(ui, t, items.len(), rows, |i| &items[i]);
                        if let Some(dest) = &self.dest {
                            ui.add(
                                Label::new(p::small(t, format!("Save under {}", dest.display())))
                                    .truncate(),
                            )
                            .on_hover_text(dest.display().to_string());
                        }
                        ui.label(p::small(
                        t,
                        if *resumable {
                            "Resume enabled. Verify saved blocks and keep progress if interrupted."
                        } else {
                            "Starting fresh. Resume is off or unavailable on one PC."
                        },
                    ));
                        ui.horizontal(|ui| {
                            if p::primary(ui, t, "Accept files").clicked() {
                                job.control.decide(true);
                            }
                            if ui.button("Decline").clicked() {
                                job.control.decide(false);
                            }
                        });
                    });
                if modal.should_close() {
                    job.control.decide(false);
                }
            }
            Stage::Progress {
                file,
                done,
                total,
                rate,
                index,
                count,
                resumed,
            } => p::panel(ui, t, |ui| {
                let fraction = *done as f32 / (*total).max(1) as f32;
                ui.label(p::section(format!(
                    "File {index} of {count}   /   {:.1}%",
                    fraction * 100.
                )));
                ui.add(Label::new(file).truncate()).on_hover_text(file);
                p::meter(ui, t, fraction, t.accent);
                let speed = if *rate > 0. {
                    let eta = total.saturating_sub(*done) as f64 / rate;
                    format!("{}/s   /   {eta:.0} s remaining", p::bytes(*rate as u64))
                } else {
                    "Verifying saved data".to_owned()
                };
                ui.label(p::small(
                    t,
                    format!("{} of {}   /   {speed}", p::bytes(*done), p::bytes(*total)),
                ));
                if let Some(reused) = resumed {
                    ui.label(format!(
                        "Resume enabled   /   {} reused   /   {} whole files skipped",
                        p::bytes(reused.bytes),
                        reused.files
                    ));
                }
            }),
        }
    }
    pub fn activity(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        if self.history.is_empty() {
            p::empty(
                ui,
                t,
                "\u{e81c}",
                "No completed transfers",
                "Verified receipts appear here for this session only.",
            );
            return;
        }
        ScrollArea::vertical().show(ui, |ui| {
            for entry in &self.history {
                p::panel(ui, t, |ui| {
                    ui.horizontal(|ui| {
                        p::badge(
                            ui,
                            t,
                            if entry.saved.is_some() {
                                "Received"
                            } else {
                                "Sent"
                            },
                        );
                        ui.label(p::section(format!(
                            "{} files   /   {}",
                            entry.count,
                            p::bytes(entry.total)
                        )));
                        ui.label(p::small(
                            t,
                            format!("{}   /   {:.1} s", entry.peer, entry.elapsed.as_secs_f32()),
                        ));
                    });
                    if let Some(reused) = entry.resumed {
                        ui.label(p::small(t, format!(
                            "Resume   /   {} reused ({} whole files)   /   {} transferred",
                            p::bytes(reused.bytes), reused.files, p::bytes(entry.total - reused.bytes)
                        )));
                    }
                    if entry.cleanup_incomplete {
                        ui.label("Receipt not acknowledged or cleanup incomplete. Check the destination before retrying; progress may remain in the resume folder.");
                    }
                    if let Some(path) = &entry.saved {
                        ui.horizontal(|ui| {
                            if ui.button("Open folder").clicked()
                                && let Err(e) = native::reveal(path)
                            {
                                self.shell.notice(e.to_string());
                            }
                            ui.add(Label::new(p::small(t, path.display().to_string())).truncate())
                                .on_hover_text(path.display().to_string());
                        });
                    }
                });
            }
        });
    }
    pub fn help(&self, ui: &mut Ui) {
        let t = self.shell.t;
        ScrollArea::vertical().show(ui,|ui|{
            for (title,text) in [
                ("1   Get ready to receive","Choose Receive, set your device name and folder, then choose Share and receive. This PC stays visible while Relay runs, even after you reopen it. Stop sharing to go back to hidden."),
                ("2   Choose a PC","On Send, drop files and folders or choose a PC on the radar first. Review the list, then Connect. You do not have to be visible to send."),
                ("3   Check both screens","Verify the same live code on both screens before the sender shares the file list. Review names and sizes before choosing Accept files. Every transfer needs fresh approval. No files are saved if you decline."),
                ("Resume after a disconnect","Enable resume on both PCs before starting. Retry with the same destination and files, compare codes and approve again. Relay checks saved blocks and sends only missing data. Open the resume folder from Receive to discard progress when idle."),
                ("Use an invitation instead","On networks that block discovery or with older versions, choose Receive > Create invitation. On the other PC, choose Send > Use invitation and enter the address and code. Compare both screens before accepting."),
            ]{p::panel(ui,t,|ui|{ui.label(p::section(title));ui.label(text);});}
        });
    }
}
