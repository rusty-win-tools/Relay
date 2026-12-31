#![windows_subsystem = "windows"]
mod batch;
mod lan;
mod nearby;
mod radar;
mod resume;
mod tls;
mod transfer;
mod views;
use anyhow::{Context as _, Result, ensure};
use pulse_ui::{self as p, eframe, egui::*};
use std::{
    collections::VecDeque,
    net::Ipv4Addr,
    path::PathBuf,
    sync::{Arc, atomic::Ordering},
    thread,
};
use transfer::{Control, Link, Receipt, Stage};

const PAGES: [(&str, &str); 4] = [
    ("\u{e724}", "Send"),
    ("\u{e896}", "Receive"),
    ("\u{e81c}", "Activity"),
    ("\u{e897}", "How to share"),
];
enum Update {
    Status(Stage),
    Files(Vec<batch::Source>, u64),
    Done(Receipt),
    Error(String),
}
struct Job {
    control: Arc<Control>,
    updates: Arc<p::Latest<Update>>,
    thread: Option<thread::JoinHandle<()>>,
    stage: Stage,
}
impl Drop for Job {
    fn drop(&mut self) {
        self.control.stop();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
struct Relay {
    shell: p::Shell,
    page: usize,
    files: Arc<Vec<batch::Source>>,
    queue_size: u64,
    job: Option<Job>,
    dest: Option<PathBuf>,
    address: String,
    code: String,
    service: nearby::Service,
    radar: nearby::Snapshot,
    sharing: bool,
    paused: bool,
    device_name: String,
    selected: Option<lan::Device>,
    ips: Vec<Ipv4Addr>,
    ip: Ipv4Addr,
    announce_invite: bool,
    allow_resume: bool,
    keep_progress: bool,
    history: VecDeque<Receipt>,
    send_confirm: bool,
    failure: Option<String>,
}
impl Relay {
    fn new(cc: &eframe::CreationContext<'_>, shell: p::Shell) -> Self {
        let ips = lan::adapter_ips();
        let mut failure = None;
        let mut service = nearby::Service::open(&cc.egui_ctx, &shell.dir);
        let restored = service.restore(&shell.dir).unwrap_or_else(|e| {
            service.restart(None);
            failure = Some(format!("Nearby sharing is paused. {e:#}"));
            None
        });
        let mut app = Self {
            shell,
            page: 0,
            files: Arc::default(),
            queue_size: 0,
            job: None,
            dest: restored.as_ref().map(|prefs| prefs.folder.clone()),
            address: String::new(),
            code: String::new(),
            service,
            radar: nearby::Snapshot::default(),
            sharing: restored.is_some(),
            paused: failure.is_some(),
            device_name: restored
                .map(|prefs| prefs.name)
                .unwrap_or_else(nearby::default_name),
            selected: None,
            ip: ips[0],
            ips,
            announce_invite: false,
            allow_resume: true,
            keep_progress: false,
            history: VecDeque::new(),
            send_confirm: false,
            failure,
        };
        app.add(
            &cc.egui_ctx,
            std::env::args_os().skip(1).map(PathBuf::from).collect(),
        );
        app
    }
    fn enable_sharing(&mut self) -> Result<()> {
        ensure!(
            self.service.primary(),
            "Use the first Relay window for nearby sharing."
        );
        let prefs = nearby::Sharing {
            name: self.device_name.trim().to_owned(),
            folder: self
                .dest
                .clone()
                .context("Choose a receive folder first.")?,
        };
        let identity = tls::Identity::create(self.keep_progress)?;
        prefs.save(&self.shell.dir)?;
        self.device_name = prefs.name.clone();
        self.service.restart(Some((prefs.name, Arc::new(identity))));
        self.radar = nearby::Snapshot::default();
        self.sharing = true;
        self.paused = false;
        self.failure = None;
        Ok(())
    }
    fn hide(&mut self) {
        self.service.restart(None);
        self.radar = nearby::Snapshot::default();
        self.sharing = false;
        self.failure = nearby::Sharing::forget(&self.shell.dir)
            .err()
            .map(|e| format!("Hidden now, but could not clear the saved sharing preference: {e}"));
        self.paused = self.failure.is_some();
    }
    fn run(
        &mut self,
        ctx: &Context,
        text: &str,
        task: impl FnOnce(Link<'_>) -> Result<Update> + Send + 'static,
    ) {
        if self.job.is_some() {
            return;
        }
        self.failure = None;
        self.service.set_busy(true);
        let control = Arc::new(Control::default());
        let updates = p::Latest::new(ctx);
        let shared = control.clone();
        let send = updates.clone();
        let thread = thread::spawn(move || {
            let link = Link {
                control: &shared,
                update: &|stage| send.post(Update::Status(stage)),
            };
            let message = match task(link) {
                Ok(update) => update,
                Err(e) => {
                    let mut error = if shared.cancel.load(Ordering::Relaxed) {
                        "Cancelled.".to_owned()
                    } else {
                        format!("{e:#}")
                    };
                    if shared.resumable.load(Ordering::Relaxed) {
                        error.push_str(" To resume, retry with the same files and destination, resume enabled and fresh approval.");
                    }
                    Update::Error(error)
                }
            };
            send.post(message);
        });
        self.job = Some(Job {
            control,
            updates,
            thread: Some(thread),
            stage: Stage::Working(text.into()),
        });
    }
    fn add(&mut self, ctx: &Context, mut files: Vec<PathBuf>) {
        if files.is_empty() || self.job.is_some() {
            return;
        }
        self.page = 0;
        if let Ok(base) = std::env::current_dir() {
            for path in &mut files {
                if path.is_relative() {
                    *path = base.join(&*path);
                }
            }
        }
        let queued = self.files.clone();
        self.run(ctx, "Preparing file list", move |link| {
            let (files, total) = batch::collect(files, &queued, &link.control.cancel)?;
            Ok(Update::Files(files, total))
        });
    }
    fn events(&mut self, ctx: &Context) {
        if let Some(snapshot) = self.service.snapshots.take() {
            self.radar = snapshot;
        }
        if let Some(incoming) = self.service.incoming.take() {
            if self.sharing
                && !self.send_confirm
                && self.job.is_none()
                && let Some(dest) = self.dest.clone()
            {
                self.run(ctx, "Connecting to a nearby sender", move |link| {
                    transfer::receive_nearby(&link, incoming, &dest).map(Update::Done)
                });
            } else {
                self.service
                    .set_busy(self.job.is_some() || self.send_confirm);
            }
        }
        if let Some(job) = &mut self.job
            && let Some(update) = job.updates.take()
        {
            if let Update::Status(stage) = update {
                if matches!(
                    stage,
                    Stage::Comparing { sending: false, .. } | Stage::Approval { .. }
                ) {
                    ctx.send_viewport_cmd(ViewportCommand::RequestUserAttention(
                        UserAttentionType::Informational,
                    ));
                }
                job.stage = stage;
            } else {
                self.job = None;
                ctx.send_viewport_cmd(ViewportCommand::RequestUserAttention(
                    UserAttentionType::Reset,
                ));
                self.service.set_busy(self.send_confirm);
                match update {
                    Update::Files(files, total) => {
                        self.queue_size = total;
                        Arc::make_mut(&mut self.files).extend(files);
                    }
                    Update::Done(receipt) => {
                        if receipt.saved.is_none() {
                            self.files = Arc::default();
                            self.queue_size = 0;
                            self.code.clear();
                            self.address.clear();
                        }
                        self.page = 2;
                        self.history.push_front(receipt);
                        self.history.truncate(30);
                        self.shell.notice("Transfer verified.");
                    }
                    Update::Error(error) => {
                        self.failure = Some(error);
                        self.send_confirm = false;
                        self.selected = None;
                        self.service.set_busy(false);
                    }
                    Update::Status(_) => unreachable!(),
                }
            }
        }
        if !self.send_confirm && self.job.is_none() {
            self.add(ctx, p::dropped(ctx));
        }
    }
    fn review(&mut self, device: Option<lan::Device>) {
        if let Some(device) = &device {
            self.address = device.addr.to_string();
            self.code.clear();
        }
        self.service.set_busy(true);
        self.selected = device;
        self.send_confirm = true;
    }
    fn send_modal(&mut self, ctx: &Context) {
        let t = self.shell.t;
        let direct = self.selected.as_ref().is_some_and(|d| d.pin.is_some());
        let title = if direct {
            "Share with a nearby PC"
        } else {
            "Review invitation"
        };
        let close = p::dialog(ctx, t, title, |ui| {
            let available = self.selected.as_ref().is_none_or(|device| {
                self.radar
                    .roster
                    .available(device, std::time::Instant::now())
            });
            if let Some(device) = &self.selected {
                radar::device_header(ui, t, device);
                if !available {
                    ui.colored_label(t.warning, "This device is busy, has changed or is no longer nearby. Select it again when available.");
                }
            } else {
                ui.add(
                    TextEdit::singleline(&mut self.address)
                        .desired_width(f32::INFINITY)
                        .hint_text("Receiver IPv4 address:port")
                        .char_limit(32),
                );
            }
            if direct {
                ui.label("Check the matching code on both screens before sharing the file list. A device name alone does not verify a PC.");
            } else {
                ui.label(
                    "Use the code from Receive. Relay checks it before sharing names and sizes.",
                );
                ui.add(
                    TextEdit::singleline(&mut self.code)
                        .desired_width(f32::INFINITY)
                        .hint_text("Invitation code")
                        .char_limit(32),
                );
            }
            if self.files.is_empty() {
                ui.label("Choose what to send to this PC.");
                ui.horizontal(|ui| {
                    if p::primary(ui, t, "Add files").clicked()
                        && let Some(paths) = rfd::FileDialog::new().pick_files()
                    {
                        self.add(ctx, paths);
                    }
                    if ui.button("Add folder").clicked()
                        && let Some(path) = rfd::FileDialog::new().pick_folder()
                    {
                        self.add(ctx, vec![path]);
                    }
                });
                return ui.button("Cancel").clicked();
            }
            ui.label(format!(
                "{} files   /   {}",
                self.files.len(),
                p::bytes(self.queue_size),
            ));
            views::offer_list(ui, t, self.files.len(), 3., |i| &self.files[i].item);
            ui.checkbox(
                &mut self.allow_resume,
                "Allow the receiver to keep and resume interrupted data",
            );
            let key = tls::normalize(&self.code);
            let ready = available
                && (direct
                    || lan::endpoint(&self.address).is_ok()
                        && key.len() == 16
                        && key.bytes().all(|b| b.is_ascii_hexdigit()));
            ui.horizontal(|ui| {
                let action = if direct { "Connect" } else { "Send offer" };
                if ui
                    .add_enabled_ui(ready, |ui| p::primary(ui, t, action))
                    .inner
                    .clicked()
                {
                    match lan::endpoint(&self.address) {
                        Ok(addr) => {
                            let files = self.files.clone();
                            let code = std::mem::take(&mut self.code);
                            let resume = self.allow_resume;
                            let device = self.selected.take().filter(|d| d.pin.is_some());
                            let name = if self.sharing {
                                self.device_name.clone()
                            } else {
                                "Windows PC".into()
                            };
                            self.run(ctx, "Connecting to receiver", move |link| {
                                let target = match &device {
                                    Some(device) => transfer::Target::Nearby(device, &name),
                                    None => transfer::Target::Invitation(addr, &code),
                                };
                                transfer::send(&link, target, &files, resume).map(Update::Done)
                            });
                        }
                        Err(e) => self.failure = Some(e.to_string()),
                    }
                    return true;
                }
                ui.button("Cancel").clicked()
            })
            .inner
        });
        if close {
            self.selected = None;
            self.send_confirm = false;
            self.service.set_busy(self.job.is_some());
        }
    }
}
impl eframe::App for Relay {
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        self.events(ctx);
        let previous = self.page;
        self.shell
            .nav(ctx, &mut self.page, &PAGES, "Local network   /   TLS 1.3");
        if self.job.is_some() {
            self.page = previous;
        }
        if self.page != previous {
            self.failure = None;
        }
        let t = self.shell.t;
        p::body(t).show(ctx, |ui| {
            if self.job.is_some() {
                self.status(ui);
                return;
            }
            p::header(ui, PAGES[self.page].1, |ui| {
                if self.page == 0 {
                    if p::primary(ui, t, "Add files").clicked()
                        && let Some(paths) = rfd::FileDialog::new().pick_files()
                    {
                        self.add(ctx, paths);
                    }
                    if ui.button("Add folder").clicked()
                        && let Some(path) = rfd::FileDialog::new().pick_folder()
                    {
                        self.add(ctx, vec![path]);
                    }
                } else if self.page == 1 && ui.button("Refresh networks").clicked() {
                    self.ips = lan::adapter_ips();
                    self.ip = self.ips[0];
                }
                p::badge(ui, t, "Direct   /   TLS 1.3");
            });
            if let Some(error) = &self.failure {
                let close = ui
                    .horizontal(|ui| {
                        let close = ui.button("Dismiss").clicked();
                        ui.add(Label::new(RichText::new(error).color(t.danger)).wrap());
                        close
                    })
                    .inner;
                if close {
                    self.failure = None;
                }
            }
            match self.page {
                0 => self.sender(ui),
                1 => self.receiver(ui),
                2 => self.activity(ui),
                _ => self.help(ui),
            }
        });
        if self.send_confirm && self.job.is_none() {
            self.send_modal(ctx);
        }
        self.shell.finish(ctx);
    }
}
fn main() {
    p::run("Relay", Relay::new)
}
