//! Askpass mode: ssh and git start `uredo "<question>"` with `UREDO_ASKPASS`
//! set when they need a passphrase, a password or a host key confirmation.
//! The answer is written to stdout; a non-zero exit code means "cancelled".

use std::sync::mpsc::Receiver;
use std::time::Duration;

use eframe::egui::{self, Align, Key, Layout, RichText};
use rust_i18n::t;

use crate::i18n::Language;
use crate::ssh::{self, Prompt, Saved};

/// Whether uredo was started as an askpass helper.
pub fn requested() -> bool {
    std::env::var_os(ssh::ASKPASS_ENV).is_some()
}

pub fn run() -> ! {
    match std::env::var(ssh::LANG_ENV) {
        Ok(code) => rust_i18n::set_locale(&code),
        Err(_) => Language::System.apply(),
    }
    let question = std::env::args().nth(1).unwrap_or_default();
    match answer(&question) {
        Some(answer) => {
            println!("{answer}");
            std::process::exit(0)
        }
        None => std::process::exit(1),
    }
}

fn answer(question: &str) -> Option<String> {
    let prompt = Prompt::parse(question);
    let mut refused = false;
    let mut late = None;
    if let Prompt::Passphrase { key } = &prompt {
        if ssh::keyring_marker(key).is_some_and(|marker| marker.exists()) {
            // ssh asks again: the saved passphrase was refused.
            refused = true;
        } else {
            match ssh::saved_passphrase_for_git(key) {
                Saved::Passphrase(saved) => {
                    mark_given(key);
                    return Some(saved);
                }
                Saved::Missing => {}
                Saved::Late(reply) => late = Some(reply),
            }
        }
    }
    if std::env::var_os(ssh::QUIET_ENV).is_some() {
        return None;
    }
    ask(question, prompt, refused, late)
}

/// Remembers that ssh got the saved passphrase of `key`.
fn mark_given(key: &str) {
    if let Some(marker) = ssh::keyring_marker(key) {
        ssh::mark(&marker);
    }
}

/// Shows the question in a small window. `late`: the keyring has not answered
/// yet; its answer closes the window.
fn ask(
    question: &str,
    prompt: Prompt,
    refused: bool,
    late: Option<Receiver<Option<String>>>,
) -> Option<String> {
    let mut result = None;
    let size = if prompt == Prompt::HostKey {
        [600.0, 200.0]
    } else {
        [480.0, 160.0]
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(t!("askpass.title"))
            .with_app_id("uredo-askpass")
            .with_inner_size(size)
            // A fixed size also makes tiling window managers float it.
            .with_resizable(false)
            .with_always_on_top(),
        centered: true,
        persist_window: false,
        // Never written: nothing is persisted. Keeps uredo's own state out of reach.
        persistence_path: Some(std::env::temp_dir().join("uredo-askpass.ron")),
        ..Default::default()
    };
    let window = AskWindow {
        question: question.trim().to_owned(),
        prompt,
        refused,
        late,
        input: String::new(),
        remember: false,
        result: &mut result,
    };
    eframe::run_native("uredo-askpass", options, Box::new(|_| Ok(Box::new(window)))).ok()?;
    result
}

struct AskWindow<'a> {
    question: String,
    prompt: Prompt,
    refused: bool,
    late: Option<Receiver<Option<String>>>,
    input: String,
    remember: bool,
    result: &'a mut Option<String>,
}

impl AskWindow<'_> {
    /// Uses the answer of the keyring if it comes after all, e.g. because the
    /// user has just unlocked it.
    fn poll_keyring(&mut self, ctx: &egui::Context) {
        let Some(reply) = &self.late else { return };
        let Ok(saved) = reply.try_recv() else {
            ctx.request_repaint_after(Duration::from_millis(250));
            return;
        };
        self.late = None;
        if let Some(saved) = saved
            && let Prompt::Passphrase { key } = &self.prompt
        {
            mark_given(key);
            *self.result = Some(saved);
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn submit(&mut self, ctx: &egui::Context, answer: String) {
        if self.remember
            && let Prompt::Passphrase { key } = &self.prompt
            && let Err(e) = ssh::save_passphrase(key, &answer)
        {
            // Ends up in git's output.
            eprintln!("uredo: {}", t!("askpass.keyring_error", error = e));
        }
        *self.result = Some(answer);
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }
}

impl eframe::App for AskWindow<'_> {
    fn persist_egui_memory(&self) -> bool {
        false
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.poll_keyring(&ctx);
        egui::CentralPanel::default_margins().show(ui, |ui| {
            if ui.input(|i| i.key_pressed(Key::Escape)) {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            if self.prompt == Prompt::HostKey {
                ui.heading(t!("askpass.unknown_host"));
                ui.add_space(6.0);
                ui.add(egui::Label::new(RichText::new(&self.question).monospace()).wrap());
                ui.add_space(8.0);
                ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                    let connect = ui.button(RichText::new(t!("askpass.connect")).strong());
                    if ui.button(t!("common.cancel")).clicked() {
                        self.submit(&ctx, "no".into());
                    }
                    if connect.clicked() {
                        self.submit(&ctx, "yes".into());
                    }
                });
                return;
            }

            match &self.prompt {
                Prompt::Passphrase { key } => {
                    ui.label(t!("askpass.passphrase_for", key = key));
                }
                _ => {
                    ui.label(&self.question);
                }
            }
            if self.refused {
                ui.colored_label(ui.visuals().warn_fg_color, t!("askpass.refused"));
            }
            if self.late.is_some() {
                ui.colored_label(ui.visuals().warn_fg_color, t!("error.keyring_silent"));
            }
            ui.add_space(4.0);
            let secret = self.prompt != Prompt::Visible;
            let field = ui.add(
                egui::TextEdit::singleline(&mut self.input)
                    .password(secret)
                    .desired_width(f32::INFINITY),
            );
            if !field.has_focus() && ctx.memory(|m| m.focused().is_none()) {
                field.request_focus();
            }
            if matches!(self.prompt, Prompt::Passphrase { .. }) {
                // Saving would wait for the keyring as well.
                ui.add_enabled(
                    self.late.is_none(),
                    egui::Checkbox::new(&mut self.remember, t!("askpass.remember")),
                );
            }
            ui.add_space(8.0);
            let mut ok = ui.input(|i| i.key_pressed(Key::Enter));
            ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                ok |= ui
                    .button(RichText::new(t!("askpass.ok")).strong())
                    .clicked();
                if ui.button(t!("common.cancel")).clicked() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
            if ok {
                let answer = self.input.clone();
                self.submit(&ctx, answer);
            }
        });
    }
}
