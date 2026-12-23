//! Google Calendar import through a calendar's "secret address in iCal format".
//!
//! An alternative to the OAuth import in `gcal.rs` for people who can't publish an OAuth
//! client: read-only, one address per calendar, nothing to set up in Google Cloud.
//! Anyone who has the address can read the calendar, so it is treated like a password and
//! kept in the OS credential store, never in SQLite, backups or error messages.
//! Events share the `gcal_events` cache with the OAuth import (`calendar_id` = "ical:…").

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use chrono::{DateTime, Duration, Local, NaiveDate, NaiveDateTime, TimeZone, Utc};
use rrule::{RRule, Tz, Unvalidated};
use serde::{Deserialize, Serialize};
use tauri::AppHandle;

use crate::db::{Db, DbResult, now_ts};
use crate::gcal::{
    DEFAULT_INTERVAL_MIN, FUTURE_DAYS, GcalReminder, ICAL_PREFIX, Imported, MIN_INTERVAL_MIN, PAST_DAYS, agent, blocking, with_db,
};

/// Key of the JSON config in the `settings` table.
const SETTING: &str = "ical";
const KEYRING_SERVICE: &str = "com.otsu.scheduleapp.ical";
/// Largest feed we accept.
const MAX_BYTES: u64 = 64 * 1024 * 1024;
/// Upper bound of instances per series inside the imported window.
const MAX_INSTANCES: u16 = 5000;

// Error codes the settings page translates.
const ERR_URL: &str = "ical_bad_url";
const ERR_DUPLICATE: &str = "ical_duplicate";
const ERR_NOT_FOUND: &str = "ical_not_found";
const ERR_NOT_CALENDAR: &str = "ical_not_calendar";
const ERR_MISSING_URL: &str = "ical_missing_url";

/// Colors given to calendars in the order they are added (the feed carries none).
const COLORS: [u32; 6] = [0x4aa8ff, 0x34c38f, 0xf5b83d, 0xf2668b, 0xb164e8, 0x22b5bf];

type CmdResult<T> = Result<T, String>;

// ---- config -------------------------------------------------------------------

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct IcalCalendar {
    /// "ical:" + random; also the `calendar_id` of the cached events and the credential key.
    pub id: String,
    pub name: String,
    pub color: u32,
    pub visible: bool,
    /// Why the last refresh of this calendar failed; its cached events are kept.
    pub error: Option<String>,
    /// Repeating events whose rule could not be read (only their first date is shown).
    pub unsupported: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct IcalConfig {
    pub calendars: Vec<IcalCalendar>,
    pub interval_min: u32,
    pub reminder: GcalReminder,
    /// Unix seconds of the last refresh in which every calendar succeeded.
    pub last_sync: Option<i64>,
}

impl Default for IcalConfig {
    fn default() -> Self {
        Self { calendars: vec![], interval_min: DEFAULT_INTERVAL_MIN, reminder: GcalReminder::Off, last_sync: None }
    }
}

impl Db {
    pub fn ical_config(&self) -> IcalConfig {
        self.setting(SETTING).ok().flatten().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }

    pub(crate) fn set_ical_config(&self, c: &IcalConfig) -> DbResult<()> {
        self.set_setting(SETTING, &serde_json::to_string(c).unwrap_or_default())
    }
}

// ---- credential store -----------------------------------------------------------

fn stored_url(id: &str) -> Option<String> {
    keyring::Entry::new(KEYRING_SERVICE, id).ok()?.get_password().ok().filter(|s| !s.is_empty())
}

fn store_url(id: &str, url: &str) -> CmdResult<()> {
    keyring::Entry::new(KEYRING_SERVICE, id)
        .and_then(|e| e.set_password(url))
        .map_err(|e| format!("could not save to the credential store: {e}"))
}

fn forget_url(id: &str) {
    if let Ok(e) = keyring::Entry::new(KEYRING_SERVICE, id) {
        let _ = e.delete_credential();
    }
}

// ---- fetching -------------------------------------------------------------------

/// Accepts only Google Calendar's own iCal addresses (secret or public).
fn normalize_url(input: &str) -> CmdResult<String> {
    let input = input.trim();
    let input = input.strip_prefix("webcal://").map_or_else(|| input.to_owned(), |rest| format!("https://{rest}"));
    let url = url::Url::parse(&input).map_err(|_| ERR_URL.to_string())?;
    let google = url.scheme() == "https" && matches!(url.host_str(), Some("calendar.google.com" | "www.google.com")) && url.port().is_none();
    // Lets a development build read a feed served from this machine.
    let local = cfg!(debug_assertions) && url.scheme() == "http" && url.host_str() == Some("127.0.0.1");
    let feed = url.path().starts_with("/calendar/ical/") && url.path().ends_with(".ics");
    if (google || local) && feed { Ok(url.into()) } else { Err(ERR_URL.into()) }
}

fn fetch(url: &str) -> CmdResult<Vec<u8>> {
    // Errors may quote the address, which is a secret.
    let clean = |e: ureq::Error| format!("Could not reach Google: {}", e.to_string().replace(url, "(address)"));
    let mut resp = agent().get(url).call().map_err(clean)?;
    match resp.status().as_u16() {
        200..=299 => resp.body_mut().with_config().limit(MAX_BYTES).read_to_vec().map_err(clean),
        // Google answers these once the address was reset or the calendar deleted.
        401 | 403 | 404 | 410 => Err(ERR_NOT_FOUND.into()),
        status => Err(format!("Google returned {status}")),
    }
}

// ---- iCalendar format (RFC 5545) ---------------------------------------------------

/// One content line: `NAME;PARAM=value:VALUE`.
#[derive(Debug, Default)]
struct Line {
    name: String,
    params: Vec<(String, String)>,
    value: String,
}

impl Line {
    fn parse(raw: &str) -> Option<Self> {
        // The first ':' or ';' outside quotes ends the name or a parameter.
        let mut parts = vec![];
        let (mut quoted, mut from, mut value) = (false, 0, None);
        for (i, c) in raw.char_indices() {
            match c {
                '"' => quoted = !quoted,
                ';' | ':' if !quoted => {
                    parts.push(&raw[from..i]);
                    from = i + 1;
                    if c == ':' {
                        value = Some(raw[from..].to_owned());
                        break;
                    }
                }
                _ => {}
            }
        }
        let mut parts = parts.into_iter();
        let name = parts.next()?.to_ascii_uppercase();
        let params = parts
            .filter_map(|p| p.split_once('='))
            .map(|(k, v)| (k.to_ascii_uppercase(), v.trim_matches('"').to_owned()))
            .collect();
        Some(Self { name, params, value: value? })
    }

    fn param(&self, key: &str) -> Option<&str> {
        self.params.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }
}

/// Joins folded lines. Works on bytes because a fold may split a multi-byte character.
fn unfold(bytes: &[u8]) -> Vec<String> {
    let mut lines: Vec<Vec<u8>> = vec![];
    for raw in bytes.split(|b| *b == b'\n') {
        let raw = raw.strip_suffix(b"\r").unwrap_or(raw);
        match (raw.first(), lines.last_mut()) {
            (Some(b' ' | b'\t'), Some(last)) => last.extend_from_slice(&raw[1..]),
            _ => lines.push(raw.to_vec()),
        }
    }
    lines.iter().map(|l| String::from_utf8_lossy(l).into_owned()).collect()
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('n' | 'N') => out.push('\n'),
                Some(other) => out.push(other),
                None => {}
            },
            _ => out.push(c),
        }
    }
    out
}

/// `-P1DT2H30M` and the like.
fn parse_duration(s: &str) -> Option<Duration> {
    let (sign, rest) = match s.strip_prefix('-') {
        Some(rest) => (-1, rest),
        None => (1, s.strip_prefix('+').unwrap_or(s)),
    };
    let mut total: i64 = 0;
    let mut n: Option<i64> = None;
    for c in rest.strip_prefix('P')?.chars() {
        if let Some(d) = c.to_digit(10) {
            n = Some(n.unwrap_or(0).checked_mul(10)?.checked_add(d.into())?);
            continue;
        }
        let unit = match c {
            'T' => continue,
            'W' => 7 * 86400,
            'D' => 86400,
            'H' => 3600,
            'M' => 60,
            'S' => 1,
            _ => return None,
        };
        total = total.checked_add(n.take()?.checked_mul(unit)?)?;
    }
    Duration::try_seconds(sign * total)
}

/// A point in time from the feed. All-day dates are midnight UTC and never shifted.
#[derive(Clone, Copy, Debug, PartialEq)]
struct When {
    at: DateTime<Tz>,
    all_day: bool,
}

impl When {
    /// The app's convention: local wall-clock time without a zone.
    fn local(self, at: DateTime<Tz>) -> NaiveDateTime {
        if self.all_day { at.naive_utc() } else { at.with_timezone(&Local).naive_local() }
    }
}

fn zone(name: &str) -> Option<Tz> {
    name.parse::<chrono_tz::Tz>().ok().map(Tz::Tz)
}

fn in_zone(tz: Tz, naive: NaiveDateTime) -> Option<DateTime<Tz>> {
    // A time skipped by a clock change moves forward an hour.
    tz.from_local_datetime(&naive).earliest().or_else(|| tz.from_local_datetime(&(naive + Duration::hours(1))).earliest())
}

fn parse_stamp(value: &str, tz: Tz) -> Option<When> {
    let value = value.trim();
    if value.len() == 8 {
        let date = NaiveDate::parse_from_str(value, "%Y%m%d").ok()?.and_hms_opt(0, 0, 0)?;
        return Some(When { at: Tz::UTC.from_utc_datetime(&date), all_day: true });
    }
    let (naive, tz) = match value.strip_suffix('Z') {
        Some(v) => (v, Tz::UTC),
        None => (value, tz),
    };
    let naive = NaiveDateTime::parse_from_str(naive, "%Y%m%dT%H%M%S").ok()?;
    Some(When { at: in_zone(tz, naive)?, all_day: false })
}

/// Every date in a (possibly comma-separated) date property.
fn parse_stamps(line: &Line, fallback: Tz) -> Vec<When> {
    let tz = line.param("TZID").and_then(zone).unwrap_or(fallback);
    line.value.split(',').filter_map(|v| parse_stamp(v, tz)).collect()
}

#[derive(Debug, Default)]
struct VEvent {
    uid: String,
    summary: Option<String>,
    description: String,
    location: String,
    url: String,
    start: Option<When>,
    end: Option<When>,
    duration: Option<Duration>,
    rrules: Vec<String>,
    rdates: Vec<When>,
    exdates: Vec<When>,
    recurrence_id: Option<When>,
    cancelled: bool,
    /// Pop-up alarms, in minutes before the start.
    alarms: Vec<i64>,
}

impl VEvent {
    fn length(&self, start: When) -> Duration {
        let length = match (self.end, self.duration) {
            (Some(end), _) => end.at.signed_duration_since(start.at),
            (None, Some(d)) => d,
            (None, None) if start.all_day => Duration::days(1),
            _ => Duration::zero(),
        };
        length.max(Duration::zero())
    }

    fn imported(&self, start: When, at: DateTime<Tz>, event_id: String) -> Imported {
        let length = self.length(start);
        let from = start.local(at);
        let to = start.local(at + length);
        Imported {
            event_id,
            title: self.summary.clone().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| "(No title)".into()),
            start: from,
            // The all-day end date is exclusive in the feed; the app stores the last day.
            end: if start.all_day { (to - Duration::days(1)).max(from) } else { to.max(from) },
            all_day: start.all_day,
            location: self.location.clone(),
            memo: self.description.clone(),
            url: self.url.clone(),
            reminder: self.alarms.iter().copied().max(),
            series: None,
        }
    }
}

#[derive(Debug, Default)]
struct Feed {
    name: Option<String>,
    events: Vec<Imported>,
    unsupported: usize,
}

fn parse_events(lines: &[String], fallback: Tz) -> Vec<VEvent> {
    let mut out = vec![];
    let mut current: Option<VEvent> = None;
    // Inside VALARM: (is a pop-up, minutes before the start).
    let mut alarm: Option<(bool, Option<i64>)> = None;
    for line in lines.iter().filter_map(|l| Line::parse(l)) {
        let value = line.value.trim();
        match (line.name.as_str(), value) {
            ("BEGIN", "VEVENT") => current = Some(VEvent::default()),
            ("END", "VEVENT") => out.extend(current.take()),
            ("BEGIN", "VALARM") => alarm = Some((false, None)),
            ("END", "VALARM") => {
                if let (Some(ev), Some((true, Some(minutes)))) = (current.as_mut(), alarm.take()) {
                    ev.alarms.push(minutes);
                }
                alarm = None;
            }
            _ => {}
        }
        if let Some((popup, minutes)) = &mut alarm {
            match line.name.as_str() {
                "ACTION" => *popup = value.eq_ignore_ascii_case("DISPLAY"),
                // Alarms relative to the end or at a fixed time are left out.
                "TRIGGER" if line.param("RELATED") != Some("END") => {
                    *minutes = parse_duration(value).map(|d| -d.num_minutes()).filter(|m| *m >= 0);
                }
                _ => {}
            }
            continue;
        }
        let Some(ev) = &mut current else { continue };
        let first = || parse_stamps(&line, fallback).into_iter().next();
        match line.name.as_str() {
            "UID" => ev.uid = value.to_owned(),
            "SUMMARY" => ev.summary = Some(unescape(&line.value)),
            "DESCRIPTION" => ev.description = unescape(&line.value),
            "LOCATION" => ev.location = unescape(&line.value),
            // Opened in the browser on click, so nothing but web links.
            "URL" if value.starts_with("https://") || value.starts_with("http://") => ev.url = value.to_owned(),
            "DTSTART" => ev.start = first(),
            "DTEND" => ev.end = first(),
            "DURATION" => ev.duration = parse_duration(value),
            "RRULE" => ev.rrules.push(value.to_owned()),
            "RDATE" => ev.rdates.extend(parse_stamps(&line, fallback)),
            "EXDATE" => ev.exdates.extend(parse_stamps(&line, fallback)),
            "RECURRENCE-ID" => ev.recurrence_id = first(),
            "STATUS" => ev.cancelled = value.eq_ignore_ascii_case("CANCELLED"),
            _ => {}
        }
    }
    out
}

/// The rule parser wants UNTIL in UTC; feeds may give a plain date or local time instead.
fn utc_until(rule: &str, start: When) -> Option<(String, Option<DateTime<Utc>>)> {
    let mut until = None;
    let mut parts = vec![];
    for part in rule.split(';').filter(|p| !p.is_empty()) {
        match part.split_once('=') {
            Some((k, v)) if k.eq_ignore_ascii_case("UNTIL") => {
                let mut end = parse_stamp(v, start.at.timezone())?;
                if end.all_day && !start.all_day {
                    // A bare date includes that whole day where the event takes place.
                    end.at = in_zone(start.at.timezone(), end.at.naive_utc() + Duration::seconds(86399))?;
                }
                let end = end.at.with_timezone(&Utc);
                parts.push(format!("UNTIL={}", end.format("%Y%m%dT%H%M%SZ")));
                until = Some(end);
            }
            _ => parts.push(part.to_owned()),
        }
    }
    Some((parts.join(";"), until))
}

/// Start times of a series between `from` and `to`; `None` when a rule can't be read.
fn expand(ev: &VEvent, start: When, from: DateTime<Tz>, to: DateTime<Tz>) -> Option<Vec<DateTime<Tz>>> {
    let mut out = vec![];
    for rule in &ev.rrules {
        let (rule, until) = utc_until(rule, start)?;
        // Splitting a series at its first date leaves a rule that ends before it starts.
        if until.is_some_and(|u| u < start.at) {
            continue;
        }
        let set = rule.parse::<RRule<Unvalidated>>().ok()?.build(start.at).ok()?;
        out.extend(set.after(from).before(to).all(MAX_INSTANCES).dates);
    }
    if ev.rrules.is_empty() {
        out.push(start.at);
    }
    out.extend(ev.rdates.iter().map(|d| d.at));
    out.sort();
    out.dedup();
    out.retain(|d| *d >= from && *d <= to);
    Some(out)
}

/// Reads a feed and expands repeating events between `from` and `to` (local dates).
fn parse(bytes: &[u8], from: NaiveDate, to: NaiveDate, local: Tz) -> CmdResult<Feed> {
    let lines = unfold(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes));
    if !lines.first().is_some_and(|l| l.trim().eq_ignore_ascii_case("BEGIN:VCALENDAR")) {
        return Err(ERR_NOT_CALENDAR.into());
    }
    let header = |name: &str| lines.iter().filter_map(|l| Line::parse(l)).find(|l| l.name == name).map(|l| unescape(&l.value));
    let mut feed = Feed { name: header("X-WR-CALNAME").filter(|n| !n.trim().is_empty()), ..Default::default() };
    let events = parse_events(&lines, header("X-WR-TIMEZONE").and_then(|n| zone(&n)).unwrap_or(local));

    // Dates of a series that were changed or cancelled one by one.
    let mut replaced: HashMap<&str, HashSet<i64>> = HashMap::new();
    for ev in &events {
        if let Some(id) = ev.recurrence_id {
            replaced.entry(&ev.uid).or_default().insert(id.at.timestamp());
        }
    }
    let lo = from.and_hms_opt(0, 0, 0).unwrap();
    let hi = (to + Duration::days(1)).and_hms_opt(0, 0, 0).unwrap();
    // A day of slack for time zones; the exact cut is made on local times below.
    let bound = |t: NaiveDateTime, slack: Duration| Tz::UTC.from_utc_datetime(&(t + slack));
    for ev in &events {
        let Some(start) = ev.start.filter(|_| !ev.cancelled) else { continue };
        let mut add = |at: DateTime<Tz>, id: String| {
            let e = ev.imported(start, at, id);
            if e.end >= lo && e.start < hi {
                feed.events.push(e);
            }
        };
        if let Some(id) = ev.recurrence_id {
            add(start.at, format!("{}/{}", ev.uid, id.at.timestamp()));
            continue;
        }
        if ev.rrules.is_empty() && ev.rdates.is_empty() {
            add(start.at, ev.uid.clone());
            continue;
        }
        let dates = expand(ev, start, bound(lo, -Duration::days(1) - ev.length(start)), bound(hi, Duration::days(1)));
        let dates = match dates {
            Some(dates) => dates,
            None => {
                feed.unsupported += 1;
                vec![start.at]
            }
        };
        let skip: HashSet<i64> = ev.exdates.iter().map(|d| d.at.timestamp()).collect();
        let changed = replaced.get(ev.uid.as_str());
        for at in dates {
            let key = at.timestamp();
            if !skip.contains(&key) && !changed.is_some_and(|c| c.contains(&key)) {
                add(at, format!("{}/{key}", ev.uid));
            }
        }
    }
    Ok(feed)
}

/// Downloads and reads one calendar.
fn load(url: &str) -> CmdResult<Feed> {
    let today = Local::now().date_naive();
    let local = zone(&crate::gsync::time_zone()).unwrap_or(Tz::UTC);
    parse(&fetch(url)?, today - Duration::days(PAST_DAYS), today + Duration::days(FUTURE_DAYS), local)
}

// ---- sync ---------------------------------------------------------------------------

/// One change at a time (timer, manual button, adding and removing can overlap).
static SYNCING: Mutex<()> = Mutex::new(());

/// Refreshes every calendar. The database lock is not held while downloading.
fn sync_now(app: &AppHandle) -> CmdResult<IcalConfig> {
    let _guard = SYNCING.lock().map_err(|_| "sync lock poisoned".to_string())?;
    let calendars = with_db(app, |db| db.ical_config())?.calendars;
    let results: Vec<(String, CmdResult<Feed>)> = calendars
        .into_iter()
        .map(|c| {
            let feed = stored_url(&c.id).ok_or_else(|| ERR_MISSING_URL.to_string()).and_then(|url| load(&url));
            (c.id, feed)
        })
        .collect();
    with_db(app, |db| db.ical_apply(results).map_err(|e| e.to_string()))?
}

impl Db {
    /// Stores refreshed calendars; a failed one keeps its cached events and notes the error.
    fn ical_apply(&self, results: Vec<(String, CmdResult<Feed>)>) -> DbResult<IcalConfig> {
        let mut config = self.ical_config();
        for (id, result) in results {
            let Some(c) = config.calendars.iter_mut().find(|c| c.id == id) else { continue };
            match result {
                Ok(feed) => {
                    self.gcal_store(&id, &feed.events)?;
                    c.unsupported = feed.unsupported;
                    c.error = None;
                }
                Err(e) => c.error = Some(e),
            }
        }
        if !config.calendars.is_empty() && config.calendars.iter().all(|c| c.error.is_none()) {
            config.last_sync = Some(now_ts());
        }
        self.set_ical_config(&config)?;
        Ok(config)
    }

    fn ical_remove(&self, id: &str) -> DbResult<IcalConfig> {
        let mut config = self.ical_config();
        config.calendars.retain(|c| c.id != id);
        if config.calendars.is_empty() {
            config.last_sync = None;
        }
        self.set_ical_config(&config)?;
        if id.starts_with(ICAL_PREFIX) {
            self.gcal_store(id, &[])?;
        }
        Ok(config)
    }
}

// ---- commands -------------------------------------------------------------------------

#[tauri::command]
pub fn ical_status(app: AppHandle) -> CmdResult<IcalConfig> {
    with_db(&app, |db| db.ical_config())
}

/// Checks the address by downloading it once, then keeps it and imports its events.
/// With `id`, gives an existing calendar a new address (after a reset or a restored backup).
#[tauri::command]
pub async fn ical_add(app: AppHandle, url: String, id: Option<String>) -> CmdResult<IcalConfig> {
    blocking(move || {
        let url = normalize_url(&url)?;
        let _guard = SYNCING.lock().map_err(|_| "sync lock poisoned".to_string())?;
        let config = with_db(&app, |db| db.ical_config())?;
        if config.calendars.iter().any(|c| Some(&c.id) != id.as_ref() && stored_url(&c.id).as_deref() == Some(&url)) {
            return Err(ERR_DUPLICATE.into());
        }
        let feed = load(&url)?;
        let existing = id.filter(|id| config.calendars.iter().any(|c| &c.id == id));
        let cal_id = existing.clone().unwrap_or_else(|| format!("{ICAL_PREFIX}{}", crate::gsync::new_device_tag()));
        store_url(&cal_id, &url)?;
        with_db(&app, |db| {
            let mut config = db.ical_config();
            if existing.is_none() {
                let color = COLORS.iter().copied().find(|c| config.calendars.iter().all(|x| x.color != *c));
                config.calendars.push(IcalCalendar {
                    id: cal_id.clone(),
                    name: feed.name.clone().unwrap_or_else(|| "Google".into()),
                    color: color.unwrap_or(COLORS[config.calendars.len() % COLORS.len()]),
                    visible: true,
                    ..Default::default()
                });
                db.set_ical_config(&config).map_err(|e| e.to_string())?;
            }
            db.ical_apply(vec![(cal_id, Ok(feed))]).map_err(|e| e.to_string())
        })?
    })
    .await
}

/// Forgets the address and deletes the calendar's imported events.
#[tauri::command]
pub async fn ical_remove(app: AppHandle, id: String) -> CmdResult<IcalConfig> {
    blocking(move || {
        let _guard = SYNCING.lock().map_err(|_| "sync lock poisoned".to_string())?;
        forget_url(&id);
        with_db(&app, |db| db.ical_remove(&id).map_err(|e| e.to_string()))?
    })
    .await
}

#[tauri::command]
pub async fn ical_sync(app: AppHandle) -> CmdResult<IcalConfig> {
    blocking(move || sync_now(&app)).await
}

/// Saves names, colors and visibility, the refresh interval and the reminder choice.
#[tauri::command]
pub fn ical_update(app: AppHandle, calendars: Vec<IcalCalendar>, interval_min: u32, reminder: GcalReminder) -> CmdResult<IcalConfig> {
    with_db(&app, |db| {
        let mut config = db.ical_config();
        for c in &mut config.calendars {
            if let Some(n) = calendars.iter().find(|n| n.id == c.id) {
                c.color = n.color;
                c.visible = n.visible;
                if !n.name.trim().is_empty() {
                    c.name = n.name.trim().to_owned();
                }
            }
        }
        config.interval_min = interval_min.max(MIN_INTERVAL_MIN);
        config.reminder = reminder.clamped();
        db.set_ical_config(&config).map_err(|e| e.to_string())?;
        Ok(config)
    })?
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKYO: Tz = Tz::Tz(chrono_tz::Asia::Tokyo);

    fn d(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    /// The local wall-clock time of a UTC instant, so tests pass in any time zone.
    fn local(utc: &str) -> NaiveDateTime {
        NaiveDateTime::parse_from_str(utc, "%Y-%m-%d %H:%M").unwrap().and_utc().with_timezone(&Local).naive_local()
    }

    fn midnight(s: &str) -> NaiveDateTime {
        d(s).and_hms_opt(0, 0, 0).unwrap()
    }

    fn feed(body: &str) -> Feed {
        let text = format!("BEGIN:VCALENDAR\nVERSION:2.0\nX-WR-CALNAME:Work\\, mine\nX-WR-TIMEZONE:Asia/Tokyo\n{body}\nEND:VCALENDAR\n");
        parse(text.replace('\n', "\r\n").as_bytes(), d("2026-06-01"), d("2027-12-31"), TOKYO).unwrap()
    }

    fn event(body: &str) -> String {
        format!("BEGIN:VEVENT\nUID:a@google.com\nSUMMARY:Test\n{body}\nEND:VEVENT")
    }

    fn starts(f: &Feed) -> Vec<NaiveDateTime> {
        let mut v: Vec<_> = f.events.iter().map(|e| e.start).collect();
        v.sort();
        v
    }

    #[test]
    fn reads_times_in_utc_in_a_zone_and_floating() {
        for start in ["DTSTART:20261007T000000Z\nDTEND:20261007T013000Z", "DTSTART;TZID=Asia/Tokyo:20261007T090000\nDURATION:PT1H30M", "DTSTART:20261007T090000\nDTEND:20261007T103000"] {
            let f = feed(&event(start));
            assert_eq!(f.events[0].start, local("2026-10-07 00:00"), "{start}");
            assert_eq!(f.events[0].end, local("2026-10-07 01:30"), "{start}");
        }
        assert_eq!(feed("").name.as_deref(), Some("Work, mine"));
    }

    #[test]
    fn all_day_events_keep_their_dates_in_every_zone() {
        let f = feed(&event("DTSTART;VALUE=DATE:20261007\nDTEND;VALUE=DATE:20261010"));
        let e = &f.events[0];
        assert!(e.all_day);
        assert_eq!((e.start, e.end), (midnight("2026-10-07"), midnight("2026-10-09")));
        // A missing end means one day.
        let f = feed(&event("DTSTART;VALUE=DATE:20261007"));
        assert_eq!(f.events[0].end, midnight("2026-10-07"));
    }

    #[test]
    fn joins_folded_lines_even_inside_a_character_and_unescapes_text() {
        let mut bytes = b"BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:u\r\nDTSTART:20261007T000000Z\r\nSUMMARY:".to_vec();
        let title = "会議".as_bytes();
        bytes.extend_from_slice(&title[..2]);
        bytes.extend_from_slice(b"\r\n ");
        bytes.extend_from_slice(&title[2..]);
        bytes.extend_from_slice(b"\r\nDESCRIPTION:a\\nb\\, c\\; d\\\\n\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n");
        let f = parse(&bytes, d("2026-06-01"), d("2027-12-31"), TOKYO).unwrap();
        assert_eq!(f.events[0].title, "会議");
        assert_eq!(f.events[0].memo, "a\nb, c; d\\n");
    }

    #[test]
    fn repeats_with_exceptions_changed_and_cancelled_dates() {
        let f = feed(&format!(
            "{}\n{}\n{}",
            event("DTSTART;TZID=Asia/Tokyo:20261005T090000\nDTEND;TZID=Asia/Tokyo:20261005T100000\nRRULE:FREQ=WEEKLY;COUNT=5;BYDAY=MO\nEXDATE;TZID=Asia/Tokyo:20261012T090000"),
            event("DTSTART;TZID=Asia/Tokyo:20261020T150000\nDTEND;TZID=Asia/Tokyo:20261020T160000\nRECURRENCE-ID;TZID=Asia/Tokyo:20261019T090000"),
            event("DTSTART;TZID=Asia/Tokyo:20261026T090000\nRECURRENCE-ID;TZID=Asia/Tokyo:20261026T090000\nSTATUS:CANCELLED"),
        ));
        assert_eq!(starts(&f), [local("2026-10-05 00:00"), local("2026-10-20 06:00"), local("2026-11-02 00:00")]);
        let ids: HashSet<_> = f.events.iter().map(|e| &e.event_id).collect();
        assert_eq!(ids.len(), 3);
    }

    #[test]
    fn until_may_be_a_date_a_local_time_or_utc() {
        for until in ["20261007", "20261007T090000", "20261007T000000Z"] {
            let f = feed(&event(&format!("DTSTART;TZID=Asia/Tokyo:20261005T090000\nRRULE:FREQ=DAILY;UNTIL={until}")));
            assert_eq!(f.events.len(), 3, "{until}");
        }
        let f = feed(&event("DTSTART;VALUE=DATE:20261005\nRRULE:FREQ=DAILY;UNTIL=20261007"));
        assert_eq!(starts(&f), [midnight("2026-10-05"), midnight("2026-10-06"), midnight("2026-10-07")]);
        // A series split at its first date is empty, not an error.
        let f = feed(&event("DTSTART;TZID=Asia/Tokyo:20261005T090000\nRRULE:FREQ=DAILY;UNTIL=20261004T145959Z"));
        assert_eq!((f.events.len(), f.unsupported), (0, 0));
    }

    #[test]
    fn long_running_series_and_month_rules() {
        // Daily since 2001 without an end: only the window is returned.
        let f = feed(&event("DTSTART;VALUE=DATE:20010101\nRRULE:FREQ=DAILY"));
        assert_eq!(starts(&f).first(), Some(&midnight("2026-06-01")));
        assert_eq!(starts(&f).last(), Some(&midnight("2027-12-31")));
        assert_eq!(f.events.len(), 579);
        let f = feed(&event("DTSTART;VALUE=DATE:20261013\nRRULE:FREQ=MONTHLY;COUNT=3;BYDAY=2TU"));
        assert_eq!(starts(&f), [midnight("2026-10-13"), midnight("2026-11-10"), midnight("2026-12-08")]);
        let f = feed(&event("DTSTART;VALUE=DATE:20200229\nRRULE:FREQ=YEARLY"));
        assert!(f.events.is_empty());
    }

    #[test]
    fn keeps_wall_clock_time_across_daylight_saving() {
        let f = feed(&event("DTSTART;TZID=America/New_York:20261031T090000\nRRULE:FREQ=DAILY;COUNT=2"));
        assert_eq!(starts(&f), [local("2026-10-31 13:00"), local("2026-11-01 14:00")]);
    }

    #[test]
    fn unreadable_rules_show_the_first_date_and_are_counted() {
        let f = feed(&event("DTSTART;VALUE=DATE:20261005\nRRULE:FREQ=SOMETIMES"));
        assert_eq!((f.events.len(), f.unsupported), (1, 1));
    }

    #[test]
    fn popup_alarms_become_reminders() {
        let alarm = |action: &str, trigger: &str| format!("BEGIN:VALARM\nACTION:{action}\nDESCRIPTION:This is a reminder\nTRIGGER:{trigger}\nEND:VALARM");
        let f = feed(&event(&format!("DTSTART:20261007T000000Z\nDESCRIPTION:mine\n{}\n{}\n{}", alarm("DISPLAY", "-P0DT0H10M0S"), alarm("DISPLAY", "-P0DT1H0M0S"), alarm("EMAIL", "-P1D"))));
        assert_eq!(f.events[0].reminder, Some(60));
        assert_eq!(f.events[0].memo, "mine");
    }

    #[test]
    fn only_google_ical_addresses_are_accepted() {
        let good = "https://calendar.google.com/calendar/ical/me%40gmail.com/private-abc/basic.ics";
        assert_eq!(normalize_url(&format!("  {good}\n")).unwrap(), good);
        assert_eq!(normalize_url(&good.replace("https://", "webcal://")).unwrap(), good);
        for bad in [
            "", "hello", "http://calendar.google.com/calendar/ical/x/basic.ics", "https://example.com/calendar/ical/x/basic.ics",
            "https://calendar.google.com.evil.com/calendar/ical/x/basic.ics", "https://calendar.google.com/calendar/embed?src=x", "file:///c:/x.ics",
        ] {
            assert_eq!(normalize_url(bad).unwrap_err(), ERR_URL, "{bad}");
        }
    }

    #[test]
    fn web_pages_are_not_calendars() {
        assert_eq!(parse(b"<!doctype html>", d("2026-01-01"), d("2026-12-31"), TOKYO).unwrap_err(), ERR_NOT_CALENDAR);
    }

    #[test]
    fn calendars_are_stored_shown_and_removed_apart_from_the_oauth_import() {
        let path = std::env::temp_dir().join(format!("nora-ical-test-{}.sqlite", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let db = Db::open(&path).unwrap();
        let cal = |id: &str| IcalCalendar { id: id.into(), name: id.into(), color: 1, visible: true, ..Default::default() };
        db.set_ical_config(&IcalConfig { calendars: vec![cal("ical:a"), cal("ical:b")], reminder: GcalReminder::Before(5), ..Default::default() }).unwrap();
        let one = || feed(&event("DTSTART;VALUE=DATE:20261007"));
        let shown = |db: &Db| db.gcal_events_between(d("2026-10-01"), d("2026-10-31")).unwrap();

        let c = db.ical_apply(vec![("ical:a".into(), Ok(one())), ("ical:b".into(), Ok(one()))]).unwrap();
        assert!(c.last_sync.is_some());
        let first = shown(&db);
        assert_eq!(first.len(), 2);
        assert!(first.iter().all(|i| i.event.id < 0 && i.event.reminder == Some(5) && i.external.as_ref().unwrap().source == "ical"));

        // A failed refresh keeps the events; so does pruning by the OAuth import.
        let c = db.ical_apply(vec![("ical:a".into(), Err(ERR_NOT_FOUND.into()))]).unwrap();
        assert_eq!(c.calendars[0].error.as_deref(), Some(ERR_NOT_FOUND));
        db.gcal_prune(&[]).unwrap();
        assert_eq!(shown(&db).len(), 2);

        // Removing one leaves the other; a late result for it is ignored.
        db.ical_remove("ical:a").unwrap();
        db.ical_apply(vec![("ical:a".into(), Ok(one()))]).unwrap();
        assert_eq!(shown(&db).len(), 1);
        assert_eq!(shown(&db)[0].external.as_ref().unwrap().calendar_id, "ical:b");
        drop(db);
        let _ = std::fs::remove_file(path);
    }
}
