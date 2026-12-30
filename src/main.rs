#![windows_subsystem = "windows"]
mod batch;
mod lan;
mod resume;
mod tls;
mod transfer;
mod views;
use anyhow::Result;
use pulse_ui::{self as p, eframe, egui::*};
use std::{
    collections::VecDeque,
    net::{Ipv4Addr, SocketAddrV4},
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
    Peers(Vec<SocketAddrV4>),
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
    peers: Vec<SocketAddrV4>,
    ips: Vec<Ipv4Addr>,
    ip: Ipv4Addr,
    discoverable: bool,
    allow_resume: bool,
    keep_progress: bool,
    history: VecDeque<Receipt>,
    send_confirm: bool,
    failure: Option<String>,
}
impl Relay {
    fn new(cc: &eframe::CreationContext<'_>, shell: p::Shell) -> Self {
        let ips = lan::adapter_ips();
        let mut app = Self {
            shell,
            page: 0,
            files: Arc::default(),
            queue_size: 0,
            job: None,
            dest: None,
            address: String::new(),
            code: String::new(),
            peers: Vec::new(),
            ip: ips[0],
            ips,
            discoverable: false,
            allow_resume: true,
            keep_progress: false,
            history: VecDeque::new(),
            send_confirm: false,
            failure: None,
        };
        app.add(
            &cc.egui_ctx,
            std::env::args_os().skip(1).map(PathBuf::from).collect(),
        );
        app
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
                        error.push_str(" To resume saved blocks, use the same files and destination with resume enabled, a new invitation and fresh approval.");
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
        if let Some(job) = &mut self.job
            && let Some(update) = job.updates.take()
        {
            if let Update::Status(stage) = update {
                job.stage = stage;
            } else {
                self.job = None;
                match update {
                    Update::Files(files, total) => {
                        self.queue_size = total;
                        Arc::make_mut(&mut self.files).extend(files);
                    }
                    Update::Peers(peers) => {
                        if peers.is_empty() {
                            self.shell.notice(
                                "No invitations announced. Enter the receiver address manually.",
                            );
                        }
                        self.peers = peers;
                    }
                    Update::Done(receipt) => {
                        if receipt.saved.is_none() {
                            self.files = Arc::default();
                            self.queue_size = 0;
                            self.code.clear();
                            self.address.clear();
                            self.peers.clear();
                        }
                        self.page = 2;
                        self.history.push_front(receipt);
                        self.history.truncate(30);
                        self.shell.notice("Transfer verified.");
                    }
                    Update::Error(error) => self.failure = Some(error),
                    Update::Status(_) => unreachable!(),
                }
            }
        }
        if !self.send_confirm && self.job.is_none() {
            self.add(ctx, p::dropped(ctx));
        }
    }
    fn send_modal(&mut self, ctx: &Context) {
        let t = self.shell.t;
        self.send_confirm = !p::dialog(ctx, t, "Send this offer?", |ui| {
            ui.label(format!(
                "{} files   /   {}   /   {}",
                self.files.len(),
                p::bytes(self.queue_size),
                self.address
            ));
            ui.label("The receiver will see the file names and sizes after the invitation code is checked. Compare the next code on both screens before accepting.");
            if self.allow_resume {
                ui.label(p::small(t, "After approval, a receiver with resume enabled can keep interrupted data and reuse verified blocks."));
            }
            ScrollArea::vertical().max_height(200.).show_rows(
                ui,
                22.,
                self.files.len(),
                |ui, range| {
                    for i in range {
                        ui.add(Label::new(p::small(t, self.files[i].item.name())).truncate());
                    }
                },
            );
            ui.horizontal(|ui| {
                if p::primary(ui, t, "Send offer").clicked() {
                    match lan::endpoint(&self.address) {
                        Ok(addr) => {
                            let files = self.files.clone();
                            let code = std::mem::take(&mut self.code);
                            let resume = self.allow_resume;
                            self.run(ctx, "Connecting to receiver", move |link| {
                                transfer::send(&link, addr, &code, &files, resume).map(Update::Done)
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
        if self.send_confirm {
            self.send_modal(ctx);
        }
        self.shell.finish(ctx);
    }
}
fn main() {
    p::run("Relay", Relay::new)
}
