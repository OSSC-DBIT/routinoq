//! The component system: small HTML builders used by every page, styled by style.css (no inline
//! style anywhere, so the CSP can forbid it). Text arguments are escaped here; arguments named
//! `inner`/`html` must already be safe HTML built from these helpers. Icons are references into
//! the page's sprite (html::layout adds the symbols a page uses).

use crate::html::esc;
use std::fmt::Write as _;

/// An icon from icons.rs, drawn in the text colour (decorative: aria-hidden).
pub fn icon(name: &str) -> String {
    debug_assert!(crate::icons::ICONS.iter().any(|(n, _)| *n == name), "unknown icon {name}");
    format!("<svg class=\"i\" aria-hidden=\"true\"><use href=\"#i-{name}\"/></svg>")
}

// ------------------------------------------------------------------ buttons and forms

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Btn {
    /// Filled with the ink colour: the one main action of a card.
    Primary,
    /// Grey fill: other actions.
    Secondary,
    /// Outlined: actions that remove or interrupt something (confirmed in a sheet first).
    Destructive,
    /// No fill until hovered.
    Ghost,
}

impl Btn {
    fn class(self) -> &'static str {
        match self {
            Btn::Primary => "btn btn-p",
            Btn::Secondary => "btn",
            Btn::Destructive => "btn btn-d",
            Btn::Ghost => "btn btn-g",
        }
    }
}

/// A submit button. `small`: the compact size (still 44 px tall on touch screens).
pub fn button(label: &str, kind: Btn, icon_name: Option<&str>, small: bool) -> String {
    format!(
        "<button class=\"{}{}\">{}<span>{}</span></button>",
        kind.class(),
        if small { " btn-sm" } else { "" },
        icon_name.map(icon).unwrap_or_default(),
        esc(label)
    )
}

/// A submit button that sends `name=value` (several actions in one form).
pub fn button_value(label: &str, kind: Btn, icon_name: Option<&str>, small: bool, name: &str, value: &str) -> String {
    format!(
        "<button class=\"{}{}\" name=\"{}\" value=\"{}\">{}<span>{}</span></button>",
        kind.class(),
        if small { " btn-sm" } else { "" },
        esc(name),
        esc(value),
        icon_name.map(icon).unwrap_or_default(),
        esc(label)
    )
}

/// The weekday chips of a schedule window: checkboxes `{prefix}mon` .. `{prefix}sun`.
pub fn day_chips(prefix: &str, on: &[bool; 7]) -> String {
    let mut o = String::from("<div class=\"days\" role=\"group\" aria-label=\"Days\">");
    for (i, k) in rtime::DAY_KEYS.iter().enumerate() {
        let _ = write!(
            o,
            "<label class=\"day\"><input type=\"checkbox\" name=\"{}{k}\" value=\"1\"{}><span>{}</span></label>",
            esc(prefix),
            if on[i] { " checked" } else { "" },
            rtime::DAY_SHORT[i]
        );
    }
    o.push_str("</div>");
    o
}

/// An icon-only submit button with an accessible name.
pub fn icon_button(label: &str, icon_name: &str, kind: Btn, attrs: &str) -> String {
    format!("<button class=\"{} btn-ic btn-sm\" aria-label=\"{l}\" title=\"{l}\"{attrs}>{}</button>", kind.class(), icon(icon_name), l = esc(label))
}

/// A link styled as a button.
pub fn link_button(href: &str, label: &str, kind: Btn, icon_name: Option<&str>, small: bool) -> String {
    format!(
        "<a class=\"{}{}\" href=\"{}\">{}<span>{}</span></a>",
        kind.class(),
        if small { " btn-sm" } else { "" },
        esc(href),
        icon_name.map(icon).unwrap_or_default(),
        esc(label)
    )
}

/// "1 device", "3 devices".
pub fn count(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

pub fn csrf_field(token: &str) -> String {
    format!("<input type=\"hidden\" name=\"csrf\" value=\"{}\">", esc(token))
}

pub fn hidden(name: &str, value: &str) -> String {
    format!("<input type=\"hidden\" name=\"{}\" value=\"{}\">", esc(name), esc(value))
}

/// A POST form with the CSRF token. `class`: extra classes ("" for none).
pub fn form(action: &str, csrf: &str, class: &str, inner: &str) -> String {
    let cls = if class.is_empty() { String::new() } else { format!(" class=\"{}\"", esc(class)) };
    format!("<form method=\"post\" action=\"{}\"{cls}>{}{inner}</form>", esc(action), csrf_field(csrf))
}

/// The row of buttons at the bottom of a card.
pub fn actions(inner: &str) -> String {
    format!("<div class=\"acts\">{inner}</div>")
}

/// A labelled field: the label above, the control, an optional help line.
pub fn field(label: &str, control: &str, help: Option<&str>) -> String {
    format!(
        "<label class=\"fld\"><span>{}</span>{control}{}</label>",
        esc(label),
        help.map(|h| format!("<small>{}</small>", esc(h))).unwrap_or_default()
    )
}

/// `<input>` with the given type, name, value and extra attributes (attrs is trusted markup).
pub fn input(kind: &str, name: &str, value: &str, attrs: &str) -> String {
    format!("<input type=\"{kind}\" name=\"{}\" value=\"{}\"{attrs}>", esc(name), esc(value))
}

/// A password input; the script adds a show/hide button (hidden without it).
pub fn password(name: &str, attrs: &str) -> String {
    format!(
        "<span class=\"pw\"><input type=\"password\" name=\"{}\"{attrs}><button type=\"button\" class=\"reveal\" hidden aria-label=\"Show password\">{}</button></span>",
        esc(name),
        icon("eye")
    )
}

/// A select with (value, label, selected) options.
pub fn select(name: &str, options: &[(String, String, bool)]) -> String {
    let mut o = format!("<span class=\"sel\"><select name=\"{}\">", esc(name));
    for (v, l, on) in options {
        let _ = write!(o, "<option value=\"{}\"{}>{}</option>", esc(v), if *on { " selected" } else { "" }, esc(l));
    }
    let _ = write!(o, "</select>{}</span>", icon("chevron-down"));
    o
}

/// An iOS-style switch row (a checkbox: sends `name=value` when on, nothing when off).
pub fn switch_row(name: &str, value: &str, label: &str, detail: Option<&str>, on: bool) -> String {
    format!(
        "<label class=\"row\"><span class=\"rl\"><b>{}</b>{}</span><input type=\"checkbox\" class=\"sw\" role=\"switch\" name=\"{}\" value=\"{}\"{}></label>",
        esc(label),
        detail.map(|d| format!("<small>{}</small>", esc(d))).unwrap_or_default(),
        esc(name),
        esc(value),
        if on { " checked" } else { "" }
    )
}

/// A radio choice as a list row: label and detail, the round control at the right.
pub fn radio_row(name: &str, value: &str, label: &str, detail: Option<&str>, on: bool) -> String {
    format!(
        "<label class=\"row\"><span class=\"rl\"><b>{}</b>{}</span><input type=\"radio\" class=\"rd\" name=\"{}\" value=\"{}\"{}></label>",
        esc(label),
        detail.map(|d| format!("<small>{}</small>", esc(d))).unwrap_or_default(),
        esc(name),
        esc(value),
        if on { " checked" } else { "" }
    )
}

/// A file field (the restore upload); the form needs enctype="multipart/form-data".
pub fn file_input(name: &str, accept: &str, attrs: &str) -> String {
    format!("<input type=\"file\" name=\"{}\" accept=\"{}\"{attrs}>", esc(name), esc(accept))
}

/// Program output in a monospace block (escaped; long lines scroll sideways).
pub fn output(text: &str) -> String {
    format!("<pre class=\"out\" tabindex=\"0\">{}</pre>", esc(text))
}

/// A progress bar without a value: something is running.
pub fn busy_bar(label: &str) -> String {
    format!("<div class=\"pbar-i\" role=\"progressbar\" aria-label=\"{}\"></div>", esc(label))
}

/// A multipart POST form (file upload) with the CSRF token.
pub fn upload_form(action: &str, csrf: &str, class: &str, inner: &str) -> String {
    let cls = if class.is_empty() { String::new() } else { format!(" class=\"{}\"", esc(class)) };
    format!("<form method=\"post\" action=\"{}\" enctype=\"multipart/form-data\"{cls}>{}{inner}</form>", esc(action), csrf_field(csrf))
}

/// A number field with - and + buttons (the buttons need the script; without it the field is a
/// plain number input).
pub fn stepper(name: &str, value: i64, min: i64, max: i64) -> String {
    format!(
        "<span class=\"stepper\"><button type=\"button\" class=\"btn btn-ic btn-sm\" data-step=\"-1\" aria-label=\"Decrease\">{}</button>\
<input type=\"number\" name=\"{}\" value=\"{value}\" min=\"{min}\" max=\"{max}\" inputmode=\"numeric\">\
<button type=\"button\" class=\"btn btn-ic btn-sm\" data-step=\"1\" aria-label=\"Increase\">{}</button></span>",
        icon("minus"),
        esc(name),
        icon("plus")
    )
}

/// A segmented control of links: (href, label, selected).
pub fn segmented(label: &str, items: &[(String, &str, bool)]) -> String {
    let mut o = format!("<nav class=\"seg\" aria-label=\"{}\">", esc(label));
    for (href, l, on) in items {
        let _ = write!(o, "<a href=\"{}\"{}>{}</a>", esc(href), if *on { " class=\"on\" aria-current=\"true\"" } else { "" }, esc(l));
    }
    o.push_str("</nav>");
    o
}

// ------------------------------------------------------------------ lists, cards, groups

/// An inset grouped list: a small header, the card, an optional footer note.
pub fn group(title: &str, inner: &str, foot: Option<&str>) -> String {
    format!(
        "<section class=\"grp\"><h2 class=\"grp-h\">{}</h2>{inner}{}</section>",
        esc(title),
        foot.map(|f| format!("<p class=\"grp-f\">{}</p>", esc(f))).unwrap_or_default()
    )
}

pub fn card(inner: &str) -> String {
    format!("<div class=\"card\">{inner}</div>")
}

/// A list row: icon tile, label and detail, a value at the right. All text escaped.
pub fn row(icon_name: Option<&str>, label: &str, detail: Option<&str>, value: Option<&str>) -> String {
    row_html(icon_name, label, detail, &value.map(esc).unwrap_or_default())
}

/// As `row`, with trusted markup at the right (a badge, a button, a form).
pub fn row_html(icon_name: Option<&str>, label: &str, detail: Option<&str>, right: &str) -> String {
    format!(
        "<div class=\"row\">{}<span class=\"rl\"><b>{}</b>{}</span>{}</div>",
        icon_name.map(|i| format!("<span class=\"ic\">{}</span>", icon(i))).unwrap_or_default(),
        esc(label),
        detail.map(|d| format!("<small>{}</small>", esc(d))).unwrap_or_default(),
        if right.is_empty() { String::new() } else { format!("<span class=\"rv\">{right}</span>") }
    )
}

/// A row that links somewhere (with a chevron).
pub fn link_row(href: &str, icon_name: &str, label: &str, detail: Option<&str>) -> String {
    format!(
        "<a class=\"row\" href=\"{}\"><span class=\"ic\">{}</span><span class=\"rl\"><b>{}</b>{}</span>{}</a>",
        esc(href),
        icon(icon_name),
        esc(label),
        detail.map(|d| format!("<small>{}</small>", esc(d))).unwrap_or_default(),
        chevron()
    )
}

pub fn chevron() -> String {
    "<svg class=\"i chev\" aria-hidden=\"true\"><use href=\"#i-chevron-right\"/></svg>".into()
}

/// Key/value list in a card; values are escaped here.
pub fn kv(items: &[(&str, String)]) -> String {
    let mut o = String::from("<dl class=\"card kv\">");
    for (k, v) in items {
        let _ = write!(o, "<div><dt>{}</dt><dd>{}</dd></div>", esc(k), esc(v));
    }
    o.push_str("</dl>");
    o
}

/// A table in a card; on a phone each row becomes a small block with the column names as labels.
/// Headers are static text, cells are escaped here. The first column is the row's title.
pub fn table(headers: &[&str], rows: &[Vec<String>]) -> String {
    if rows.is_empty() {
        return card(&empty("inbox", "Nothing here yet", None));
    }
    let mut o = String::from("<div class=\"card tw stack\"><table><thead><tr>");
    for h in headers {
        let _ = write!(o, "<th scope=\"col\">{}</th>", esc(h));
    }
    o.push_str("</tr></thead><tbody>");
    for r in rows {
        o.push_str("<tr>");
        for (i, c) in r.iter().enumerate() {
            let _ = write!(o, "<td data-label=\"{}\">{}</td>", esc(headers.get(i).copied().unwrap_or("")), esc(c));
        }
        o.push_str("</tr>");
    }
    o.push_str("</tbody></table></div>");
    o
}

/// A table whose cells are trusted markup (built with esc and these helpers). Each row comes with
/// its trusted attributes (an id, data-row for the filter). `actions`: the last column holds
/// buttons (kept on one line, right-aligned).
pub fn table_html(id: &str, headers: &[&str], rows: &[(String, Vec<String>)], actions: bool) -> String {
    let mut o = format!("<div class=\"card tw stack\"><table{}><thead><tr>", if id.is_empty() { String::new() } else { format!(" id=\"{}\"", esc(id)) });
    for h in headers {
        let _ = write!(o, "<th scope=\"col\">{}</th>", esc(h));
    }
    o.push_str("</tr></thead><tbody>");
    for (attrs, cells) in rows {
        let _ = write!(o, "<tr{attrs}>");
        for (i, c) in cells.iter().enumerate() {
            let last = actions && i + 1 == cells.len();
            let _ = write!(o, "<td data-label=\"{}\"{}>{c}</td>", esc(headers.get(i).copied().unwrap_or("")), if last { " class=\"acts-c\"" } else { "" });
        }
        o.push_str("</tr>");
    }
    o.push_str("</tbody></table></div>");
    o
}

/// An empty state: a round icon, a title and a short text.
pub fn empty(icon_name: &str, title: &str, text: Option<&str>) -> String {
    format!(
        "<div class=\"empty\"><span class=\"ei\">{}</span><b>{}</b>{}</div>",
        icon(icon_name),
        esc(title),
        text.map(|t| format!("<p>{}</p>", esc(t))).unwrap_or_default()
    )
}

// ------------------------------------------------------------------ status

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tone {
    /// Grey fill.
    Plain,
    /// Ink fill: online, on, hot.
    Solid,
    /// Outline: offline, off, guest.
    Line,
}

/// A small pill. `dot`: a status dot before the text.
pub fn badge(text: &str, tone: Tone, dot: bool) -> String {
    let cls = match tone {
        Tone::Plain => "badge",
        Tone::Solid => "badge b-solid",
        Tone::Line => "badge b-line",
    };
    format!("<span class=\"{cls}\">{}{}</span>", if dot { "<i class=\"dot\"></i>" } else { "" }, esc(text))
}

/// Banners in the page flow. Never role="alert": that is the temperature banner's alone.
pub fn note(msg: &str) -> String {
    format!("<div class=\"note\" role=\"note\">{}<p>{}</p></div>", icon("info"), esc(msg))
}

pub fn warn(msg: &str) -> String {
    format!("<div class=\"note n-warn\" role=\"status\">{}<p>{}</p></div>", icon("triangle-alert"), esc(msg))
}

pub fn error_box(msg: &str) -> String {
    format!("<div class=\"note n-err\" role=\"status\">{}<p>{}</p></div>", icon("circle-alert"), esc(msg))
}

/// The status line after a redirect ("Change queued ..."); the script floats it as a toast.
pub fn toast(msg: &str, link: Option<(&str, &str)>) -> String {
    format!(
        "<div class=\"toast\" role=\"status\">{}<p>{}</p>{}</div>",
        icon("circle-check"),
        esc(msg),
        link.map(|(h, l)| format!("<a href=\"{}\">{}</a>", esc(h), esc(l))).unwrap_or_default()
    )
}

/// A progress bar (0..max). `live`: the /api/live key the script refreshes it from.
pub fn progress(value: f64, max: f64, label: &str, live: Option<&str>) -> String {
    let v = if value.is_finite() { value.clamp(0.0, max) } else { 0.0 };
    format!(
        "<progress class=\"pbar\" value=\"{v:.1}\" max=\"{max:.1}\" aria-label=\"{}\"{}></progress>",
        esc(label),
        live.map(|k| format!(" data-live-p=\"{}\"", esc(k))).unwrap_or_default()
    )
}

/// A progress ring with the value in its middle. `pct` 0..100.
pub fn ring(pct: Option<f64>, label: &str, value: &str, live: Option<(&str, &str)>) -> String {
    let p = pct.filter(|p| p.is_finite()).map(|p| p.clamp(0.0, 100.0)).unwrap_or(0.0);
    let (lr, lv) = match live {
        Some((r, v)) => (format!(" data-live-r=\"{}\"", esc(r)), format!(" data-live-k=\"{}\"", esc(v))),
        None => (String::new(), String::new()),
    };
    // r = 15.9155: the circumference is 100, so the dash array is the percentage itself
    format!(
        "<span class=\"ring\" role=\"img\" aria-label=\"{l}: {v}\"><svg viewBox=\"0 0 36 36\" aria-hidden=\"true\"><circle class=\"rt\" cx=\"18\" cy=\"18\" r=\"15.9155\"/>\
<circle class=\"rv\" cx=\"18\" cy=\"18\" r=\"15.9155\" stroke-dasharray=\"{p:.1} 100\"{lr}/></svg><b{lv}>{v}</b></span>",
        l = esc(label),
        v = esc(value)
    )
}

/// A skeleton placeholder line (loading or "no data yet").
pub fn skeleton(width_class: &str) -> String {
    format!("<span class=\"sk {}\" aria-hidden=\"true\"></span>", esc(width_class))
}

// ------------------------------------------------------------------ tiles and the hero

/// A stat tile: label with icon, one big value, a detail line, an optional sparkline or ring.
pub struct Tile {
    pub label: &'static str,
    pub icon: &'static str,
    pub value: String,
    pub detail: String,
    pub hot: bool,
    /// The /api/live keys for the value and the detail.
    pub live: Option<(&'static str, &'static str)>,
    /// Trusted markup under the value (sparkline, progress).
    pub extra: String,
}

pub fn tiles(items: &[Tile]) -> String {
    let mut o = String::from("<div class=\"tiles\">");
    for t in items {
        let (lv, ld) = match t.live {
            Some((v, d)) => (format!(" data-live-k=\"{v}\""), format!(" data-live-k=\"{d}\"")),
            None => (String::new(), String::new()),
        };
        let _ = write!(
            o,
            "<div class=\"tile{}\"><span class=\"tl\">{}<span>{}</span></span><b class=\"tv\"{lv}>{}</b><small class=\"td\"{ld}>{}</small>{}</div>",
            if t.hot { " hot" } else { "" },
            icon(t.icon),
            esc(t.label),
            esc(&t.value),
            esc(&t.detail),
            t.extra
        );
    }
    o.push_str("</div>");
    o
}

// ------------------------------------------------------------------ confirmation sheets

/// The link that opens sheet `id` (works without script: the sheet is shown by :target).
pub fn sheet_link(id: &str, label: &str, kind: Btn, icon_name: Option<&str>, small: bool) -> String {
    link_button(&format!("#sheet-{id}"), label, kind, icon_name, small)
}

/// The three dots at the end of a row: opens sheet `id` with everything that can be done to it.
pub fn menu_link(id: &str, label: &str) -> String {
    format!("<a class=\"{} btn-ic btn-sm\" href=\"#sheet-{}\" aria-label=\"{l}\" title=\"{l}\">{}</a>", Btn::Ghost.class(), esc(id), icon("ellipsis"), l = esc(label))
}

/// A confirmation sheet: title, text, and the trusted form that does it. Cancel closes it.
pub fn sheet(id: &str, title: &str, text: &str, form_html: &str) -> String {
    format!(
        "<div class=\"sheet\" id=\"sheet-{id}\" role=\"dialog\" aria-modal=\"true\" aria-labelledby=\"sheet-{id}-t\">\
<a class=\"sheet-bg\" href=\"#close\" tabindex=\"-1\" aria-label=\"Cancel\"></a><div class=\"sheet-card\">\
<h2 id=\"sheet-{id}-t\">{}</h2>{}<div class=\"sheet-acts\">{form_html}<a class=\"btn\" href=\"#close\">{}</a></div></div></div>",
        esc(title),
        if text.is_empty() { String::new() } else { format!("<p>{}</p>", esc(text)) },
        if form_html.contains("<form") { "Cancel" } else { "Close" },
        id = esc(id)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn components_escape_their_text() {
        let h = "\"><script>x</script>";
        for s in [
            button(h, Btn::Primary, Some("check"), false),
            icon_button(h, "x", Btn::Ghost, ""),
            menu_link(h, h),
            link_button(h, h, Btn::Secondary, None, true),
            hidden(h, h),
            form(h, h, h, ""),
            field(h, "", Some(h)),
            input("text", h, h, ""),
            select(h, &[(h.into(), h.into(), true)]),
            switch_row(h, h, h, Some(h), true),
            segmented(h, &[(h.into(), h, true)]),
            group(h, "", Some(h)),
            row(Some("wifi"), h, Some(h), Some(h)),
            link_row(h, "wifi", h, Some(h)),
            kv(&[(h, h.into())]),
            table(&[h], &[vec![h.into()]]),
            empty("inbox", h, Some(h)),
            badge(h, Tone::Solid, true),
            note(h),
            warn(h),
            error_box(h),
            toast(h, Some((h, h))),
            progress(1.0, 2.0, h, Some(h)),
            ring(Some(50.0), h, h, Some((h, h))),
            sheet("x", h, h, ""),
            radio_row(h, h, h, Some(h), true),
            file_input(h, h, ""),
            output(h),
            busy_bar(h),
            upload_form(h, h, h, ""),
            tiles(&[Tile { label: "L", icon: "cpu", value: h.into(), detail: h.into(), hot: true, live: None, extra: String::new() }]),
        ] {
            assert!(!s.contains("<script"), "{s}");
            assert!(!s.contains("style="), "{s}");
        }
    }

    #[test]
    fn ring_and_progress_values_are_clamped() {
        assert!(ring(Some(250.0), "CPU", "x", None).contains("stroke-dasharray=\"100.0 100\""));
        assert!(ring(None, "CPU", "x", None).contains("stroke-dasharray=\"0.0 100\""));
        assert!(ring(Some(f64::NAN), "CPU", "x", None).contains("stroke-dasharray=\"0.0 100\""));
        assert!(progress(-5.0, 10.0, "m", None).contains("value=\"0.0\""));
        assert!(progress(f64::INFINITY, 10.0, "m", None).contains("value=\"0.0\""));
        assert!(table(&["a"], &[]).contains("Nothing here yet"));
        assert!(table(&["Name", "IP"], &[vec!["x".into(), "1".into()]]).contains("<td data-label=\"IP\">1</td>"));
    }
}
