use crate::{Relay, Stage, Update, lan, resume, tls, transfer};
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
impl Relay {
    pub fn sender(&mut self, ui: &mut Ui) {
        let t = self.shell.t;
        p::panel(ui, t, |ui| {
            ui.horizontal(|ui| {
                ui.label(p::section("Receiver"));
                if ui.button("Find nearby").clicked() {
                    self.run(
                        ui.ctx(),
                        "Listening for invitations for four seconds",
                        |link| lan::nearby(&link.control.cancel).map(Update::Peers),
                    );
                }
                if !self.peers.is_empty() {
                    ComboBox::from_id_salt("peers")
                        .selected_text(format!("{} nearby", self.peers.len()))
                        .show_ui(ui, |ui| {
                            for addr in &self.peers {
                                if ui
                                    .selectable_value(
                                        &mut self.address,
                                        addr.to_string(),
                                        addr.to_string(),
                                    )
                                    .changed()
                                {
                                    self.code.clear();
                                }
                            }
                        });
                }
            });
            ui.label(p::small(
                t,
                "Enter the address and invitation code shown on the other PC.",
            ));
            ui.horizontal(|ui| {
                let width = (ui.available_width() - 176.) * 0.5;
                for (text, hint) in [
                    (&mut self.address, "IPv4 address:port"),
                    (&mut self.code, "XXXX-XXXX-XXXX-XXXX"),
                ] {
                    ui.add(
                        TextEdit::singleline(text)
                            .desired_width(width)
                            .margin(Margin::symmetric(10, 8))
                            .char_limit(32)
                            .hint_text(hint),
                    );
                }
                let key = tls::normalize(&self.code);
                let ready = !self.files.is_empty()
                    && !self.address.is_empty()
                    && key.len() == 16
                    && key.bytes().all(|b| b.is_ascii_hexdigit());
                if ui
                    .add_enabled_ui(ready, |ui| p::primary(ui, t, "Review offer"))
                    .inner
                    .clicked()
                {
                    self.send_confirm = true;
                }
            });
            ui.checkbox(
                &mut self.allow_resume,
                "Allow the receiver to keep and resume interrupted transfers",
            );
        });
        if self.files.is_empty() {
            p::empty(
                ui,
                t,
                "\u{e8b7}",
                "Drop files and folders here",
                "Choose up to 2,048 files. Names and sizes are shown for review before sending.",
            );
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
        ScrollArea::vertical().show_rows(ui, p::ROW, self.files.len(), |ui, range| {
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
                ui.label(p::section("Destination"));
                ui.horizontal(|ui| {
                    if ui.button("Choose folder").clicked()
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
                    ui.checkbox(&mut self.keep_progress, "Keep and resume interrupted transfers");
                    if let Some(dest) = &self.dest
                        && ui.button("Open resume folder").clicked()
                        && let Err(e) = resume::folder(dest)
                            .and_then(|path| Ok(native::reveal(&path)?))
                    {
                        self.shell.notice(e.to_string());
                    }
                });
                if self.keep_progress {
                    ui.label(p::small(t, "Saves unencrypted blocks in .relay-resume-v1 here. Allow up to twice the transfer size. Retry with this folder, a new invitation and fresh approval."));
                }
            });
            p::panel(ui, t, |ui| {
                ui.label(p::section("Network"));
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
                    ui.checkbox(&mut self.discoverable, "Announce this invitation to nearby Relay users")
                });
                ui.label(p::small(t, "Only the selected interface listens. Discovery sends the address and port, never the code. The invitation expires after five minutes or one connection."));
                if ui.add_enabled_ui(self.dest.is_some(), |ui| p::primary(ui, t, "Create invitation")).inner.clicked() {
                    let dest = self.dest.clone().unwrap();
                    let (ip, announce, resume) = (self.ip, self.discoverable, self.keep_progress);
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
                ui.label("Enter this address and invitation code in Send on the other PC.");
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
                items,
                total,
                compare,
                resumable,
            } => {
                p::panel(ui, t, |ui| {
                    ui.label(p::section(format!(
                        "{} files   /   {}   /   From {peer}",
                        items.len(),
                        p::bytes(*total)
                    )));
                    ui.label("Accept only if the sender shows the same comparison code.");
                    code(ui, t, compare);
                    if let Some(dest) = &self.dest {
                        ui.add(
                            Label::new(p::small(t, format!("Save under {}", dest.display())))
                                .truncate(),
                        );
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
                        if p::primary(ui, t, "Match and accept").clicked() {
                            job.control.decide(true);
                        }
                        if ui.button("Decline").clicked() {
                            job.control.decide(false);
                        }
                    });
                });
                ui.spacing_mut().item_spacing.y = p::UNIT;
                ScrollArea::vertical().show_rows(ui, p::ROW, items.len(), |ui, range| {
                    for i in range {
                        let item = &items[i];
                        p::row(
                            ui,
                            t,
                            &[
                                (&item.name(), 0.78, Align::Min),
                                (&p::bytes(item.bytes), 0.22, Align::Max),
                            ],
                            false,
                            false,
                        )
                        .on_hover_text(item.name());
                    }
                });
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
                ("1   Create an invitation","On the receiving PC choose Receive, a destination and your local IPv4 address. Turn on announcements to appear in Find nearby."),
                ("2   Review and send","On the sending PC add files or folders, choose a nearby invitation or enter its address, then type the invitation code and review the list."),
                ("3   Check both screens","Match the second code on both PCs before accepting. Files are sent over TLS 1.3 and verified before the receiver publishes the new folder."),
                ("Resume after a disconnect","Enable resume on both PCs before the first transfer. For each retry, choose the same destination and files, create a new invitation and compare codes again. Relay checks saved blocks and sends only missing data. To discard progress, open the resume folder from Receive and remove it when idle."),
                ("Connection tips","Use the same private network on both devices. If discovery is blocked, use the displayed address and port. A failed or expired invitation requires a new code."),
            ]{p::panel(ui,t,|ui|{ui.label(p::section(title));ui.label(text);});}
        });
    }
}
