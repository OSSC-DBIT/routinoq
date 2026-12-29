//! The Diagnostics and Backup pages, and rweb's side of the diagnostics helper: a job per run,
//! fed line by line from rweb-diag's socket while the page reloads itself (README "Diagnostics").

use crate::backup::{Change, FileDiff};
use crate::diag::{self, Family, Kind, Mark, Req};
use crate::html::dur;
use crate::ui::{self, Btn, Tone, badge, card, error_box, field, form, group, note, row, row_html, warn};
use std::collections::VecDeque;
use std::fmt::Write as _;
use std::path::Path;

// ------------------------------------------------------------------ diagnostics jobs

pub struct Job {
    pub id: String,
    pub req: Req,
    pub started: u64,
    pub lines: Vec<String>,
    /// None while it runs.
    pub verdict: Option<Result<(), String>>,
    pub finished: Option<u64>,
}

impl Job {
    pub fn title(&self) -> String {
        match self.req.kind {
            Kind::Check => "Check internet".into(),
            k => format!("{} {}", k.label(), self.req.host),
        }
    }
}

/// The last few runs (in memory; gone when rweb restarts). One runs at a time.
#[derive(Default)]
pub struct Jobs {
    list: VecDeque<Job>,
}

pub const KEEP_JOBS: usize = 8;

impl Jobs {
    pub fn busy(&self) -> bool {
        self.list.iter().any(|j| j.verdict.is_none())
    }

    pub fn start(&mut self, req: Req, now: u64) -> String {
        let id: String = crate::auth::random_token().chars().take(16).collect();
        self.list.push_back(Job { id: id.clone(), req, started: now, lines: Vec::new(), verdict: None, finished: None });
        while self.list.len() > KEEP_JOBS {
            match self.list.iter().position(|j| j.verdict.is_some()) {
                Some(i) => {
                    self.list.remove(i);
                }
                None => break,
            }
        }
        id
    }

    pub fn get(&self, id: &str) -> Option<&Job> {
        self.list.iter().find(|j| j.id == id)
    }

    pub fn line(&mut self, id: &str, l: String) {
        if let Some(j) = self.list.iter_mut().find(|j| j.id == id) {
            if j.lines.len() < diag::MAX_LINES {
                j.lines.push(l);
            }
        }
    }

    pub fn finish(&mut self, id: &str, v: Result<(), String>, now: u64) {
        if let Some(j) = self.list.iter_mut().find(|j| j.id == id) {
            j.verdict = Some(v);
            j.finished = Some(now);
        }
    }

    /// Newest first.
    pub fn recent(&self) -> Vec<&Job> {
        self.list.iter().rev().collect()
    }
}

/// One request to rweb-diag over its socket; every output line goes to `on_line`.
pub async fn talk(socket: &Path, req: &Req, mut on_line: impl FnMut(String)) -> Result<(), String> {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};
    let mut s = tokio::net::UnixStream::connect(socket)
        .await
        .map_err(|e| format!("the diagnostics helper is not available ({}: {e}); on the board: sudo deploy web", socket.display()))?;
    s.write_all(req.line().as_bytes()).await.map_err(|e| format!("sending the request: {e}"))?;
    let mut rd = tokio::io::BufReader::new(s.take((diag::MAX_OUTPUT * 2) as u64));
    let mut buf = Vec::new();
    let mut n_lines = 0;
    loop {
        buf.clear();
        let n = rd.read_until(b'\n', &mut buf).await.map_err(|e| format!("reading the answer: {e}"))?;
        if n == 0 {
            return Err("the helper stopped without a result".into());
        }
        let line = String::from_utf8_lossy(&buf);
        if let Some(v) = diag::verdict(&line) {
            return v;
        }
        n_lines += 1;
        if n_lines <= diag::MAX_LINES {
            on_line(diag::clean(&line));
        }
    }
}

// ------------------------------------------------------------------ the Diagnostics page

fn kind_icon(k: Kind) -> &'static str {
    match k {
        Kind::Ping => "activity",
        Kind::Trace => "route",
        Kind::Dns => "search",
        Kind::Check => "globe",
    }
}

/// "took 3 s, 2 min ago" (under a second: "took under 1 s").
fn took(started: u64, finished: u64, now: u64) -> String {
    let t = finished.saturating_sub(started);
    format!("took {}, {} ago", if t == 0 { "under 1 s".to_string() } else { dur(t) }, dur(now.saturating_sub(finished)))
}

fn job_view(j: &Job, now: u64) -> String {
    let (tag, when) = match (&j.verdict, j.finished) {
        (None, _) => (badge("Running", Tone::Solid, true), format!("running for {}", dur(now.saturating_sub(j.started)))),
        (Some(Ok(())), Some(f)) => (badge("Done", Tone::Plain, false), took(j.started, f, now)),
        (Some(Err(_)), Some(f)) => (badge("Failed", Tone::Line, false), took(j.started, f, now)),
        (Some(_), None) => (badge("Done", Tone::Plain, false), String::new()),
    };
    let detail = format!("{}{when}", if j.req.family == Family::Auto { String::new() } else { format!("{} · ", j.req.family.label()) });
    let mut c = String::from("<div class=\"card\">");
    c.push_str(&row_html(Some(kind_icon(j.req.kind)), &j.title(), Some(&detail), &tag));
    if j.verdict.is_none() {
        c.push_str(&ui::busy_bar(&format!("{} is running", j.title())));
    }
    if j.req.kind == Kind::Check {
        let mut rest = Vec::new();
        for l in &j.lines {
            match diag::mark(l) {
                Some((m, text)) => {
                    let (label, d) = text.split_once(": ").unwrap_or((text, ""));
                    let (icon, b) = match m {
                        Mark::Ok => ("check", badge("OK", Tone::Plain, false)),
                        Mark::Warn => ("triangle-alert", badge("Note", Tone::Line, false)),
                        Mark::Fail => ("x", badge("Failed", Tone::Solid, false)),
                    };
                    c.push_str(&row_html(Some(icon), label, Some(d), &b));
                }
                None => rest.push(l.as_str()),
            }
        }
        if !rest.is_empty() {
            c.push_str(&ui::output(&rest.join("\n")));
        }
    } else {
        c.push_str(&ui::output(&j.lines.join("\n")));
    }
    if let Some(Err(e)) = &j.verdict {
        c.push_str(&row(Some("circle-alert"), "Result", Some(e), None));
    }
    c.push_str("</div>");
    c
}

/// The form's current values: (kind, family, host).
pub struct DiagForm<'a> {
    pub kind: Kind,
    pub family: Family,
    pub host: &'a str,
}

pub fn diag_page(job: Option<&Job>, recent: &[&Job], f: &DiagForm, now: u64, csrf: &str, err: Option<&str>) -> String {
    let mut out = String::new();
    if let Some(e) = err {
        out.push_str(&error_box(e));
    }
    if let Some(j) = job {
        out.push_str(&group("Result", &job_view(j, now), if j.verdict.is_none() { Some("This page reloads by itself until it is done.") } else { None }));
    }
    let kinds: Vec<(String, String, bool)> = [Kind::Ping, Kind::Trace, Kind::Dns].iter().map(|k| (k.key().to_string(), k.label().to_string(), *k == f.kind)).collect();
    let fams: Vec<(String, String, bool)> = [Family::Auto, Family::V4, Family::V6].iter().map(|x| (x.key().to_string(), x.label().to_string(), *x == f.family)).collect();
    let inner = format!(
        "{}{}{}{}",
        field("Host name or IP address", &ui::input("text", "host", f.host, " maxlength=\"253\" required autocomplete=\"off\" autocapitalize=\"off\" spellcheck=\"false\" placeholder=\"example.com\""), Some("A name like example.com, or an address like 1.1.1.1 or 2606:4700:4700::1111.")),
        field("Test", &ui::select("kind", &kinds), None),
        field("IP version", &ui::select("family", &fams), None),
        ui::actions(&ui::button("Run", Btn::Primary, Some("play"), false))
    );
    out.push_str(&group(
        "Ping, traceroute, DNS lookup",
        &form("/diag/run", csrf, "card", &inner),
        Some("Run from the router itself. Ping sends 4 echo requests; traceroute one probe per hop, up to 20 hops; DNS lookup asks the router's DNS (what your devices use) and the uplink's."),
    ));
    let check = form(
        "/diag/run",
        csrf,
        "card",
        &format!(
            "{}{}{}",
            ui::hidden("kind", "check"),
            row(Some("globe"), "Check internet", Some("Default route, gateway, a ping to 1.1.1.1, the router's and the uplink's DNS, an HTTP request"), None),
            ui::actions(&ui::button("Check internet", Btn::Secondary, Some("globe"), false))
        ),
    );
    out.push_str(&group("Is the internet working?", &check, None));
    if recent.iter().any(|j| job.is_none_or(|x| x.id != j.id)) {
        let mut c = String::from("<div class=\"card\">");
        for j in recent.iter().filter(|j| job.is_none_or(|x| x.id != j.id)) {
            let state = match &j.verdict {
                None => "running".to_string(),
                Some(Ok(())) => format!("done {} ago", dur(now.saturating_sub(j.finished.unwrap_or(now)))),
                Some(Err(_)) => format!("failed {} ago", dur(now.saturating_sub(j.finished.unwrap_or(now)))),
            };
            c.push_str(&ui::link_row(&format!("/diag?job={}", j.id), kind_icon(j.req.kind), &j.title(), Some(&state)));
        }
        c.push_str("</div>");
        out.push_str(&group("Earlier runs", &c, Some("Kept until rweb restarts (the last 8).")));
    }
    out
}

// ------------------------------------------------------------------ the Backup page

/// A backup with the secrets that `rweb apply` is preparing (or has prepared).
pub enum Prepared {
    Waiting,
    Ready,
    Failed(String),
    /// Downloaded already, or older than an hour.
    Gone,
}

pub fn backup_page(files: &[String], prepared: Option<(&str, &Prepared)>, csrf: &str, err: Option<&str>) -> String {
    let mut out = String::new();
    if let Some(e) = err {
        out.push_str(&error_box(e));
    }
    if let Some((id, p)) = prepared {
        let body = match p {
            Prepared::Waiting => format!(
                "<div class=\"card\">{}{}</div>",
                row(Some("archive"), "Preparing the backup with passwords and keys", Some("rweb apply (root) checks the admin password and collects the files."), None),
                ui::busy_bar("Preparing the backup")
            ),
            Prepared::Ready => form(
                "/backup/fetch",
                csrf,
                "card",
                &format!(
                    "{}{}{}",
                    ui::hidden("id", id),
                    row(Some("key-round"), "The backup with passwords and keys is ready", Some("It can be downloaded once, within an hour; then it is deleted from the router."), None),
                    ui::actions(&ui::button("Download it", Btn::Primary, Some("download"), false))
                ),
            ),
            Prepared::Failed(m) => error_box(&format!("The backup with passwords and keys was not made: {m}")),
            Prepared::Gone => note("That backup was downloaded already or has expired."),
        };
        out.push_str(&group("Backup with passwords and keys", &body, None));
    }
    let list = if files.is_empty() { "none of the settings files exist yet".to_string() } else { files.join(", ") };
    let inner = format!(
        "{}{}{}{}{}",
        row(Some("archive"), "Settings files", Some(&list), Some(&files.len().to_string())),
        ui::switch_row("secrets", "1", "Include passwords and keys", Some("Wi-Fi passwords, the WireGuard keys, the bot tokens, the admin password hash"), false),
        field("Admin password (only with passwords and keys)", &ui::password("password", " autocomplete=\"current-password\" maxlength=\"256\""), None),
        warn("A backup with passwords and keys lets anyone who gets the file join your Wi-Fi, take over the VPN and the bots. Keep it offline, like a password."),
        ui::actions(&ui::button("Download backup", Btn::Primary, Some("download"), false))
    );
    out.push_str(&group(
        "Back up the settings",
        &form("/backup/download", csrf, "card", &inner),
        Some("One JSON file with the configuration of every service (Wi-Fi, DHCP/DNS, WAN, firewall, bots, alerts, SQM, UPnP, VPN, mDNS, this page). Without passwords and keys unless you include them."),
    ));
    let up = ui::upload_form(
        "/backup/restore",
        csrf,
        "card",
        &format!(
            "{}{}",
            field("Backup file", &ui::file_input("file", ".json,application/json", " required"), Some("A file downloaded from this page.")),
            ui::actions(&ui::button("Check this backup", Btn::Secondary, Some("upload"), false))
        ),
    );
    out.push_str(&group(
        "Restore",
        &up,
        Some("Nothing changes yet: the next page shows what would change, after every file has passed its own service's check. A restore never changes file or program paths, and never this page's own settings (rweb.toml)."),
    ));
    out
}

/// One file of an uploaded backup, as the restore page shows it.
pub struct RestoreRow {
    pub name: String,
    pub what: String,
    /// None: it is not restored (`skip` says why).
    pub diff: Option<FileDiff>,
    pub skip: Option<String>,
    /// The path rule refuses it (and with it the whole restore).
    pub refused: Option<String>,
}

pub enum CheckState {
    Pending,
    Passed(String),
    Failed(String),
}

pub fn restore_page(id: &str, origin: &str, rows: &[RestoreRow], check: &CheckState, csrf: &str, err: Option<&str>) -> String {
    let mut out = String::new();
    if let Some(e) = err {
        out.push_str(&error_box(e));
    }
    let changing = rows.iter().filter(|r| r.diff.as_ref().is_some_and(|d| d.change != Change::Unchanged) && r.refused.is_none()).count();
    let refused: Vec<&String> = rows.iter().filter_map(|r| r.refused.as_ref()).collect();
    let mut c = String::from("<div class=\"card\">");
    for r in rows {
        let (icon, tag, detail) = match (&r.refused, &r.skip, &r.diff) {
            (Some(why), _, _) => ("ban", badge("Refused", Tone::Solid, false), why.clone()),
            (None, Some(why), _) => ("circle-dot", badge("Skipped", Tone::Line, false), why.clone()),
            (None, None, Some(d)) => match d.change {
                Change::New => ("plus", badge("New", Tone::Plain, false), format!("{} · {} lines", r.what, d.added)),
                Change::Unchanged => ("check", badge("Unchanged", Tone::Line, false), r.what.clone()),
                Change::Changed => ("pencil", badge("Changed", Tone::Solid, false), format!("{} · {} added, {} removed", r.what, ui::count(d.added, "line"), d.removed)),
                Change::Secret => ("key-round", badge("Replaced", Tone::Plain, false), format!("{} · contents not shown", r.what)),
            },
            (None, None, None) => ("circle-dot", badge("Skipped", Tone::Line, false), r.what.clone()),
        };
        c.push_str(&row_html(Some(icon), &r.name, Some(&detail), &tag));
        if let Some(d) = &r.diff {
            if !d.keys.is_empty() {
                c.push_str("<ul class=\"keys\">");
                for (k, how) in d.keys.iter().take(12) {
                    let _ = write!(c, "<li><b>{}</b> {how}</li>", crate::html::esc(k));
                }
                if d.keys.len() > 12 {
                    let _ = write!(c, "<li>and {} more</li>", d.keys.len() - 12);
                }
                c.push_str("</ul>");
            }
        }
    }
    c.push_str("</div>");
    out.push_str(&group(&format!("Backup from {origin}"), &c, Some("Changed keys are listed by name; values are not shown here.")));
    let (body, ok) = match check {
        CheckState::Pending => (
            format!("<div class=\"card\">{}{}</div>", row(Some("file-check"), "Checking every file with its service", Some("apd --check-config, routerd --check-config, rfw check ... in a private temporary directory"), None), ui::busy_bar("Checking")),
            false,
        ),
        CheckState::Passed(m) => (card(&row(Some("circle-check"), "Every file passed its check", Some(m), None)), true),
        CheckState::Failed(m) => (error_box(m), false),
    };
    out.push_str(&group("Check", &body, None));
    if !refused.is_empty() {
        out.push_str(&error_box("This backup cannot be restored from the web page (see Refused above). Nothing was changed."));
    } else if ok && changing > 0 {
        let inner = format!(
            "{}{}{}{}",
            ui::hidden("id", id),
            warn("Restoring replaces these files (the old ones are kept as .prev) and restarts the services concerned: the Wi-Fi drops for a few seconds, a changed firewall rolls back unless you confirm it, and restored Wi-Fi passwords and keys apply at once (a restored admin password when rweb restarts)."),
            field("Admin password", &ui::password("password", " autocomplete=\"current-password\" required maxlength=\"256\""), None),
            ui::actions(&ui::button(&format!("Restore {changing} file{}", if changing == 1 { "" } else { "s" }), Btn::Destructive, Some("archive"), false))
        );
        out.push_str(&group("Restore", &form("/backup/restore-apply", csrf, "card", &inner), None));
    } else if ok {
        out.push_str(&note("Nothing to restore: every file is the same as on the router (or skipped)."));
    }
    out.push_str(&format!("<div class=\"grp\">{}</div>", ui::link_button("/backup", "Back to Backup", Btn::Ghost, None, false)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pages::tests::{HOSTILE, assert_clean};

    #[test]
    fn pages_escape_hostile_output_and_names() {
        for h in HOSTILE {
            let mut jobs = Jobs::default();
            let req = Req::new(Kind::Dns, Family::Auto, "example.com").unwrap();
            let id = jobs.start(req, 100);
            jobs.line(&id, h.to_string());
            jobs.line(&id, format!("OK   {h}: {h}"));
            jobs.finish(&id, Err(h.to_string()), 105);
            let c = jobs.start(Req::new(Kind::Check, Family::Auto, "").unwrap(), 106);
            jobs.line(&c, format!("FAIL {h}: {h}"));
            let recent = jobs.recent();
            let f = DiagForm { kind: Kind::Ping, family: Family::V6, host: h };
            assert_clean(&diag_page(jobs.get(&id), &recent, &f, 110, h, Some(h)), h);
            assert_clean(&diag_page(jobs.get(&c), &recent, &f, 110, h, None), h);
            assert_clean(&backup_page(&[h.to_string()], Some((h, &Prepared::Failed(h.to_string()))), h, Some(h)), h);
            let rows = vec![
                RestoreRow { name: h.into(), what: h.into(), diff: Some(crate::backup::diff(Some("a = 1"), &format!("a = 2\n[\"{}\"]\nb = 1\n", h.replace('\\', "\\\\").replace('"', "\\\"")))), skip: None, refused: Some(h.into()) },
                RestoreRow { name: h.into(), what: h.into(), diff: None, skip: Some(h.into()), refused: None },
            ];
            assert_clean(&restore_page(h, h, &rows, &CheckState::Failed(h.into()), h, Some(h)), h);
            assert_clean(&restore_page(h, h, &rows[1..], &CheckState::Passed(h.into()), h, None), h);
        }
    }

    #[test]
    fn jobs_keep_the_last_runs_and_one_runs_at_a_time() {
        let mut j = Jobs::default();
        let r = || Req::new(Kind::Ping, Family::Auto, "example.com").unwrap();
        let first = j.start(r(), 1);
        assert!(j.busy());
        j.finish(&first, Ok(()), 2);
        assert!(!j.busy());
        for i in 0..20 {
            let id = j.start(r(), 3 + i);
            for k in 0..(diag::MAX_LINES + 10) {
                j.line(&id, format!("{k}"));
            }
            assert_eq!(j.get(&id).unwrap().lines.len(), diag::MAX_LINES);
            j.finish(&id, Ok(()), 4 + i);
        }
        assert_eq!(j.recent().len(), KEEP_JOBS);
        assert!(j.get(&first).is_none());
        assert_eq!(first.len(), 16);
    }
}
