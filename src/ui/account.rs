//! Signing up, signing in, and the computers of an account.
use super::{App, Post, look::*};
use crate::{cloud::{self, Account, Computer}, core::Cmd, history::{clock_text, day_text}};
use egui::*;
use std::{sync::mpsc, thread, time::{Duration, Instant}};

/// By the computer's id: the list can change while a question is open.
#[derive(Default, PartialEq, Clone)]
enum Ask { #[default] Nothing, Use(String), Forget(String), Delete }
#[derive(Default)]
pub struct Form {
    new: bool, name: String, email: String, password: String, ask: Ask, /// Id and new name of the computer being renamed.
    rename: Option<(String, String)>,
    busy: Option<mpsc::Receiver<Result<String, String>>>, said: Option<Result<String, String>>,
    /// Read from disk about once a second.
    known: Option<(Instant, Option<Account>, Vec<Computer>, String)>,
}

impl App {
    /// Runs away from the window, which keeps working. The background part picks up the result.
    fn account_job(&mut self, ctx: &Context, job: impl FnOnce() -> Result<String, String> + Send + 'static) {
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        self.account.busy = Some(rx);
        self.account.said = None;
        thread::spawn(move || { let _ = tx.send(job()); ctx.request_repaint(); });
    }

    pub fn account_page(&mut self, ui: &mut Ui, t: &Skin) {
        if let Some(r) = self.account.busy.as_ref().and_then(|b| b.try_recv().ok()) {
            if r.is_ok() { self.account.password.clear(); self.account.ask = Ask::Nothing; let _ = self.tx.send(Post::Cmd(Cmd::Sync)); }
            self.account.busy = None;
            self.account.said = Some(r);
            self.account.known = None;
        }
        if self.account.known.as_ref().is_none_or(|k| k.0.elapsed() > Duration::from_secs(1)) { self.account.known = Some((Instant::now(), cloud::account(), cloud::computers(), cloud::this_computer())); }
        let (_, account, computers, me) = self.account.known.clone().unwrap_or((Instant::now(), None, vec![], String::new()));
        match account { Some(a) if !a.expired => self.signed_in(ui, t, &a, &computers, &me), a => self.signed_out(ui, t, a.as_ref()) }
    }

    fn account_said(&self, ui: &mut Ui, t: &Skin) {
        if self.account.busy.is_some() { t.dim(ui, "One moment"); }
        match &self.account.said { Some(Ok(m)) => { ui.add(Label::new(RichText::new(m).color(t.accent)).wrap()); } Some(Err(m)) => { ui.add(Label::new(RichText::new(m).color(HOT)).wrap()); } None => {} }
    }

    fn signed_out(&mut self, ui: &mut Ui, t: &Skin, old: Option<&Account>) {
        if !cloud::ready() { t.section(ui, "Account", "", |ui| t.dim(ui, "Accounts are not switched on in this copy of Vanta yet.")); return; }
        t.section(ui, if self.account.new { "Create an account" } else { "Sign in" }, "Your play time follows you to every computer. Vanta works without an account too.", |ui| {
            if old.is_some() { ui.label(RichText::new("You were signed out. Sign in again.").color(WARM)); }
            ui.horizontal(|ui| for (v, n) in [(false, "Sign in"), (true, "Create an account")] { if ui.selectable_label(self.account.new == v, n).clicked() { self.account.new = v; self.account.said = None; } });
            ui.add_space(6.0);
            let f = &mut self.account;
            let mut enter = false;
            let mut row = |ui: &mut Ui, n: &str, v: &mut String, hidden: bool| ui.horizontal(|ui| {
                cell(ui, 110.0, n);
                let r = field(ui, TextEdit::singleline(v).password(hidden).char_limit(200).desired_width(300.0));
                enter |= r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            });
            if f.new { row(ui, "Username", &mut f.name, false); }
            row(ui, "E-mail", &mut f.email, false);
            row(ui, "Password", &mut f.password, true);
            ui.add_space(6.0);
            let ok = f.busy.is_none() && !f.email.trim().is_empty() && !f.password.is_empty() && !(f.new && f.name.trim().is_empty());
            let (new, name, email, password) = (f.new, f.name.clone(), f.email.clone(), f.password.clone());
            ui.horizontal(|ui| {
                let go = ui.add_enabled_ui(ok, |ui| t.primary(ui, if new { "Create account" } else { "Sign in" }).clicked()).inner;
                if ok && (go || enter) { self.account_job(ui.ctx(), move || if new { cloud::sign_up(&name, &email, &password) } else { cloud::sign_in(&email, &password) }); }
                else if !new && ui.add_enabled(self.account.busy.is_none() && !email.trim().is_empty(), Button::new("Forgot password")).on_disabled_hover_text("Fill in your e-mail first").clicked() { self.account_job(ui.ctx(), move || cloud::forgot(&email)); }
            });
            self.account_said(ui, t);
        });
        t.section(ui, "What is saved", "", |ui| t.dim(ui, "Your username and e-mail, your games with their play times and sessions, and a copy of each computer's settings. Your AI key, Epic sign-in, replays and reports stay on this PC. Google Firebase stores it and checks your password; Vanta does not keep the password."));
    }

    fn signed_in(&mut self, ui: &mut Ui, t: &Skin, a: &Account, computers: &[Computer], me: &str) {
        let when = |x: i64| format!("{}, {}", day_text(x), clock_text(x));
        let free = self.account.busy.is_none();
        t.section(ui, if a.name.is_empty() { "Your account" } else { &a.name }, &a.email, |ui| {
            ui.label(if a.synced > 0 { format!("Up to date since {}", when(a.synced).to_lowercase()) } else { "Fetching your games".into() });
            ui.horizontal(|ui| {
                if ui.button("Update now").clicked() { let _ = self.tx.send(Post::Cmd(Cmd::Sync)); }
                if ui.button("Sign out").on_hover_text("Everything on this PC stays").clicked() { cloud::sign_out(); self.account.known = None; self.account.said = None; }
            });
            self.account_said(ui, t);
        });
        t.section(ui, "Your computers", "Play time is shared by itself. Settings stay with each computer, unless you take them over here.", |ui| {
            if computers.is_empty() { t.dim(ui, "Nothing yet."); }
            for c in computers {
                let here = c.id == me;
                ui.horizontal(|ui| {
                    if self.account.rename.as_ref().is_some_and(|r| r.0 == c.id) {
                        cell(ui, 210.0, RichText::new(if here { cloud::windows_name() } else { cloud::split_name(&c.name).0.to_string() }).font(bold(17.0)));
                        let name = &mut self.account.rename.as_mut().unwrap().1;
                        let e = field(ui, TextEdit::singleline(name).hint_text("Nickname").char_limit(40).desired_width(196.0));
                        let done = e.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                        if ui.button("Save").clicked() || done {
                            let name = self.account.rename.take().unwrap().1.trim().to_string();
                            if name.is_empty() { self.cfg.computer_names.remove(&c.id); } else { self.cfg.computer_names.insert(c.id.clone(), name); }
                            // In this order: the new name has to be known before it is sent.
                            let _ = self.tx.send(Post::Config(Box::new(self.cfg.clone())));
                            if here { let _ = self.tx.send(Post::Cmd(Cmd::Sync)); }
                        }
                        if ui.button("Cancel").clicked() { self.account.rename = None; }
                        return;
                    }
                    // The real name stays, the nickname stands below it.
                    let (real, sent) = cloud::split_name(&c.name);
                    let real = if here { cloud::windows_name() } else { real.to_string() };
                    let nick = self.cfg.computer_names.get(&c.id).cloned().or_else(|| (!here && !sent.is_empty()).then(|| sent.to_string()));
                    ui.allocate_ui_with_layout(vec2(210.0, 30.0), Layout::top_down(Align::Min), |ui| {
                        ui.set_width(210.0);
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.add(Label::new(RichText::new(&real).font(bold(17.0))).truncate());
                        if let Some(n) = &nick { ui.add(Label::new(RichText::new(n).color(t.accent)).truncate()); }
                    });
                    if ui.button(if nick.is_some() { "Edit nickname" } else { "Add nickname" }).on_hover_text(if here { "Your other computers show it too" } else { "Shown on this computer" }).clicked() { self.account.rename = Some((c.id.clone(), nick.clone().unwrap_or_default())); }
                    cell(ui, 130.0, RichText::new(if here { "This computer".to_string() } else { when(c.at) }).color(if here { t.accent } else { t.dim }));
                    if here { return; }
                    match self.account.ask.clone() {
                        Ask::Use(n) if n == c.id => {
                            if t.primary(ui, "Replace settings here").clicked() {
                                self.account.said = Some(match self.cfg.adopt(&c.settings) { Some(n) => { self.cfg = n; self.changed(true); Ok(format!("This computer now uses the settings of {}. Its games and folders stayed.", c.name)) } None => Err("These settings come from a newer Vanta. Update this one first.".into()) });
                                self.account.ask = Ask::Nothing;
                            }
                            if ui.button("Cancel").clicked() { self.account.ask = Ask::Nothing; }
                        }
                        Ask::Forget(n) if n == c.id => {
                            if ui.add_enabled(free, Button::new(RichText::new("Remove it and its sessions").color(HOT))).clicked() { let id = c.id.clone(); self.account_job(ui.ctx(), move || cloud::forget(&id)); }
                            if ui.button("Cancel").clicked() { self.account.ask = Ask::Nothing; }
                        }
                        _ => {
                            if ui.button("Use its settings").clicked() { self.account.ask = Ask::Use(c.id.clone()); }
                            if ui.button("Remove").clicked() { self.account.ask = Ask::Forget(c.id.clone()); }
                        }
                    }
                });
            }
        });
        t.section(ui, "Delete account", "Removes the account and everything saved in it. What is on this PC stays.", |ui| {
            if self.account.ask != Ask::Delete { if ui.button("Delete account").clicked() { self.account.ask = Ask::Delete; self.account.password.clear(); } return; }
            ui.horizontal(|ui| {
                field(ui, TextEdit::singleline(&mut self.account.password).password(true).hint_text("Your password").desired_width(220.0));
                let p = self.account.password.clone();
                if ui.add_enabled(free && !p.is_empty(), Button::new(RichText::new("Delete for good").color(HOT))).clicked() { self.account_job(ui.ctx(), move || cloud::delete(&p)); }
                if ui.button("Cancel").clicked() { self.account.ask = Ask::Nothing; self.account.password.clear(); }
            });
        });
    }
}
