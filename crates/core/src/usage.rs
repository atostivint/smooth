//! How much of an AI plan is used up, read from what the tools leave on this PC.
use crate::config::{Ai, Number, Seat};
use crate::date::{Date, DAY};
use serde_json::Value;

#[derive(Clone, Debug, PartialEq)]
pub struct Window {
    /// What is limited, when it is not simply everything: a model, a feature.
    pub label: String,
    /// Per cent.
    pub used: f32,
    /// Unix seconds; 0 when nobody said.
    pub resets_at: i64,
    pub length: i64,
}

/// One account somewhere.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    /// Stays the same from one reading to the next, whoever did the reading.
    pub id: String,
    pub name: String,
    /// Whose service it is; may be the same as the name.
    pub maker: String,
    pub windows: Vec<Window>,
    /// When the numbers were written, Unix seconds.
    pub seen: i64,
    /// How often a limit can still be reset by hand.
    pub spare: u32,
}

/// Something worth telling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Turn {
    NearlyOut,
    Fresh,
}
const NEARLY: f32 = 90.0;

/// What happened between two readings of the same limit, in per cent.
pub fn turn(was: f32, is: f32) -> Option<Turn> {
    match (was >= NEARLY, is >= NEARLY) {
        (false, true) => Some(Turn::NearlyOut),
        (true, false) if is < was / 2.0 => Some(Turn::Fresh),
        _ => None,
    }
}

impl Window {
    /// The window as of `now`: after its reset nothing is used.
    pub fn current(&self, now: i64) -> Window {
        let over = self.resets_at > 0 && now >= self.resets_at;
        Window { used: if over { 0.0 } else { self.used }, ..self.clone() }
    }
    /// How much of its time has gone by, 0–1.
    pub fn gone(&self, now: i64) -> Option<f32> {
        let left = self.resets_at - now;
        (self.length > 0 && left > 0 && left <= self.length).then_some(1.0 - left as f32 / self.length as f32)
    }
    /// In how many seconds it will be used up, if things go on like this and that is before the reset.
    pub fn runs_out(&self, now: i64) -> Option<i64> {
        let left = self.resets_at - now;
        let gone = self.length - left;
        // The first moments of a window say little about the rest.
        if left <= 0 || gone <= self.length / 20 || self.used <= 1.0 {
            return None;
        }
        let empty = ((100.0 - self.used) * gone as f32 / self.used) as i64;
        (empty < left).then_some(empty.max(0))
    }
}

impl Plan {
    /// The one number that stands for the whole plan.
    pub fn main(&self, which: Number, now: i64) -> Option<Window> {
        // A limit on everything says more than one on a single model.
        let whole: Vec<_> = self.windows.iter().filter(|w| w.label.is_empty()).collect();
        let from = if whole.is_empty() { self.windows.iter().collect() } else { whole };
        let from = from.into_iter().map(|w| w.current(now));
        match which {
            Number::Fullest => from.max_by(|a, b| a.used.total_cmp(&b.used)),
            Number::Session => from.min_by_key(|w| w.length),
            Number::Week => from.min_by_key(|w| (w.length - 7 * DAY).abs()),
        }
    }
}

/// Where each account is shown. Unless told otherwise, the first account of each of the first three
/// services is on the bar.
pub fn seats(cfg: &Ai, plans: &[Plan]) -> Vec<Seat> {
    let mut makers: Vec<&str> = vec![];
    plans
        .iter()
        .map(|p| {
            let first = !makers.contains(&p.maker.as_str());
            if first {
                makers.push(&p.maker);
            }
            cfg.accounts.get(&p.id).copied().unwrap_or(if first && makers.len() <= 3 { Seat::Bar } else { Seat::Panel })
        })
        .collect()
}

/// The same account can be read in more than one way: keep the newest numbers, in the order of first sight. When a limit starts over is
/// as true as before if only an older reading says it.
pub fn merge(all: Vec<Plan>) -> Vec<Plan> {
    let mut out: Vec<Plan> = vec![];
    for p in all {
        match out.iter_mut().find(|o| o.id == p.id) {
            Some(o) => {
                let old = if p.seen > o.seen { std::mem::replace(o, p) } else { p };
                for w in o.windows.iter_mut().filter(|w| w.resets_at == 0) {
                    let same = old.windows.iter().find(|x| x.label == w.label && x.length == w.length && x.resets_at > o.seen);
                    w.resets_at = same.map_or(0, |x| x.resets_at);
                }
            }
            None => out.push(p),
        }
    }
    out
}

fn num(v: &Value, keys: &[&str]) -> Option<f64> {
    keys.iter().find_map(|k| v.get(k)).and_then(|x| x.as_f64().or_else(|| x.as_str()?.parse().ok()))
}
/// Whole seconds, within reason: what is read may be anything.
fn secs(n: f64) -> i64 {
    n.clamp(0.0, 1e11) as i64
}
fn length(minutes: Option<f64>) -> i64 {
    secs(minutes.unwrap_or(0.0) * 60.0)
}
/// A moment as Unix seconds, or written out: `2026-12-26T17:50:51.000Z`.
fn moment(v: &Value) -> Option<i64> {
    if let Some(n) = v.as_f64() {
        // Some count in thousandths.
        return Some(secs(if n > 1e11 { n / 1000.0 } else { n }));
    }
    let s = v.as_str()?;
    let day = Date::parse(s.get(..10)?)?;
    let part = |r: std::ops::Range<usize>| s.get(r).and_then(|x| x.parse::<i64>().ok());
    let mut t = day.days() * DAY;
    if s.len() > 10 {
        t += part(11..13)? * 3600 + part(14..16)? * 60 + part(17..19).unwrap_or(0);
    }
    // `+02:00` at the end.
    let zone = s.len().checked_sub(6).and_then(|i| s.get(i..)).filter(|z| s.len() > 19 && z.starts_with(['+', '-']) && z.as_bytes()[3] == b':');
    if let Some(z) = zone {
        let away = z.get(1..3)?.parse::<i64>().ok()? * 3600 + z.get(4..6)?.parse::<i64>().ok()? * 60;
        t -= if z.starts_with('-') { -away } else { away };
    }
    Some(t)
}

/// What Claude Code passes to a status line command on stdin.
pub fn claude(json: &str, seen: i64) -> Option<Plan> {
    let v: Value = serde_json::from_str(json).ok()?;
    let limits = v.get("rate_limits")?;
    let win = |k: &str, length: i64| {
        let w = limits.get(k)?;
        Some(Window { label: String::new(), used: num(w, &["used_percentage"])? as f32, resets_at: secs(num(w, &["resets_at"])?), length })
    };
    let windows: Vec<_> = [win("five_hour", 5 * 3600), win("seven_day", 7 * DAY)].into_iter().flatten().collect();
    (!windows.is_empty()).then(|| Plan { id: "claude".into(), name: "Claude".into(), maker: "Claude".into(), windows, seen, spare: 0 })
}

/// Session files arrive in descending modification order. A later write can be
/// unrelated to limits, so compare the readings themselves until no newer one can fit.
pub fn newest_codex<T>(files: &[(i64, T)], signed_in: Option<i64>, read: impl Fn(&T) -> Option<Vec<u8>>) -> Option<Plan> {
    let mut best: Option<Plan> = None;
    for (at, file) in files {
        if signed_in.is_some_and(|t| *at <= t) || best.as_ref().is_some_and(|p| p.seen >= *at) {
            break;
        }
        let Some(bytes) = read(file) else { continue };
        // File timestamps alone cannot establish which side of a sign-in a reading belongs to.
        let fallback = if signed_in.is_some() { 0 } else { *at };
        let Some(plan) = codex(&String::from_utf8_lossy(&bytes), fallback) else { continue };
        if signed_in.is_some_and(|t| plan.seen <= t) {
            continue;
        }
        if best.as_ref().is_none_or(|p| p.seen < plan.seen) {
            best = Some(plan);
        }
    }
    best
}
/// The history the Claude app keeps of the limits of the plan. It does not say when they start over, so a limit counts as over once all
/// of its time has gone by since.
pub fn claude_app(json: &str, now: i64) -> Option<Plan> {
    let v: Value = serde_json::from_str(json).ok()?;
    let (seen, last) = v.get("samples")?.as_array()?.iter().filter_map(|s| Some((secs(num(s, &["t"])? / 1000.0), s.get("u")?))).max_by_key(|s| s.0)?;
    let win = |k: &str, length: i64| {
        let used = num(last, &[k])?.clamp(0.0, 100.0) as f32;
        Some(Window { label: String::new(), used: if now - seen >= length { 0.0 } else { used }, resets_at: 0, length })
    };
    let windows: Vec<_> = [win("fh", 5 * 3600), win("sd", 7 * DAY)].into_iter().flatten().collect();
    (!windows.is_empty()).then(|| Plan { id: "claude".into(), name: "Claude".into(), maker: "Claude".into(), windows, seen, spare: 0 })
}

/// The last limits recorded in a Codex session file (one JSON object per line).
pub fn codex(jsonl: &str, seen: i64) -> Option<Plan> {
    jsonl.lines().rev().filter(|l| l.contains("rate_limits")).find_map(|l| {
        let v: Value = serde_json::from_str(l).ok()?;
        if v.get("type").is_some_and(|t| t != "event_msg") || v.pointer("/payload/type").is_some_and(|t| t != "token_count") {
            return None;
        }
        let limits = v.pointer("/payload/rate_limits").or_else(|| v.get("rate_limits"))?;
        // Extra limits (for example, a single model) can follow the plan in the same session.
        if limits.get("limit_id").and_then(Value::as_str).is_some_and(|id| !id.is_empty() && id != "codex") {
            return None;
        }
        // Later writes to the session do not make this reading newer.
        let seen = v.get("timestamp").and_then(moment).unwrap_or(seen);
        let mut windows = vec![];
        for k in ["primary", "secondary"] {
            let Some(w) = limits.get(k).filter(|w| w.is_object()) else { continue };
            let long = num(w, &["window_minutes"]).map(|m| length(Some(m))).unwrap_or(if k == "primary" { 5 * 3600 } else { 7 * DAY });
            let resets_at = num(w, &["resets_at", "resetsAt", "reset_at"]).map(secs).or_else(|| num(w, &["resets_in_seconds"]).map(|t| seen + secs(t))).unwrap_or(0);
            windows.push(Window { label: String::new(), used: num(w, &["used_percent", "usedPercent"])? as f32, resets_at, length: long });
        }
        (!windows.is_empty()).then(|| Plan { id: "codex".into(), name: "Codex".into(), maker: "Codex".into(), windows, seen, spare: 0 })
    })
}

/// One of the files in which T3 Code keeps what it knows about a provider.
pub fn t3(json: &str) -> Option<Plan> {
    let v: Value = serde_json::from_str(json).ok()?;
    let text = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default();
    if v.get("enabled").and_then(Value::as_bool) == Some(false) {
        return None;
    }
    let limits = v.get("usageLimits")?;
    let windows: Vec<_> = limits
        .get("windows")?
        .as_array()?
        .iter()
        .filter_map(|w| {
            let label = w.get("label").and_then(Value::as_str).unwrap_or_default();
            Some(Window {
                label: if ["", "Session", "Weekly", "Monthly", "Overall"].contains(&label) { String::new() } else { label.into() },
                used: num(w, &["usedPercent"])? as f32,
                resets_at: w.get("resetsAt").and_then(moment).unwrap_or(0),
                length: length(num(w, &["windowDurationMins"])),
            })
        })
        .collect();
    let (driver, instance) = (text("driver"), text("instanceId"));
    let maker = match driver {
        "claudeAgent" => "Claude".into(),
        "opencode" => "OpenCode".into(),
        d => crate::i18n::capital(d),
    };
    let id = match instance {
        "claudeAgent" => "claude",
        "" => driver,
        i => i,
    };
    if windows.is_empty() || id.is_empty() {
        return None;
    }
    Some(Plan {
        id: id.into(),
        name: if text("displayName").is_empty() { maker.clone() } else { text("displayName").into() },
        maker,
        windows,
        seen: limits.get("checkedAt").and_then(moment).unwrap_or(0),
        spare: limits.pointer("/resetCredits/availableCount").and_then(Value::as_u64).unwrap_or(0) as u32,
    })
}

/// Numbers somebody writes down for us: one account, a list of them, or `{"accounts": […]}`.
/// `{"name": "…", "windows": [{"label": "…", "used": 42, "of": 100, "resets_at": …, "minutes": 10080}]}`
pub fn own(json: &str, from: &str, seen: i64) -> Vec<Plan> {
    if let Some(p) = t3(json) {
        return vec![p];
    }
    let Ok(v) = serde_json::from_str::<Value>(json) else { return vec![] };
    let list = match v.get("accounts").unwrap_or(&v) {
        Value::Array(a) => a.clone(),
        one => vec![one.clone()],
    };
    let plan = |v: &Value| {
        let name = v.get("name")?.as_str()?.to_string();
        let one = |w: &Value| {
            let of = num(w, &["of"]).filter(|o| *o > 0.0).unwrap_or(100.0);
            Some(Window {
                label: w.get("label").and_then(Value::as_str).unwrap_or_default().into(),
                used: (num(w, &["used"])? / of * 100.0).clamp(0.0, 100.0) as f32,
                resets_at: w.get("resets_at").and_then(moment).unwrap_or(0),
                length: length(num(w, &["minutes"])),
            })
        };
        let windows: Vec<_> = v.get("windows")?.as_array()?.iter().filter_map(one).collect();
        let seen = v.get("seen").and_then(moment).unwrap_or(seen);
        (!windows.is_empty()).then(|| Plan { id: format!("{from}#{name}"), maker: name.clone(), name, windows, seen, spare: 0 })
    };
    list.iter().filter_map(plan).collect()
}

/// The stable part of an id: what comes before the window in `gemini-weekly`.
fn base(id: &str) -> String {
    let mut out = String::new();
    let lower = id.to_ascii_lowercase();
    let cut = ["-weekly", "-5h", "-daily", "-monthly", "-session"].iter().find_map(|s| lower.strip_suffix(s)).unwrap_or(&lower);
    for c in cut.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_end_matches('-').to_string()
}

/// What the Antigravity CLI reports (`agy usage --json`): one account for each group of models,
/// because each group has limits of its own. The buckets say how much is left, the rest is used.
pub fn antigravity(json: &str, seen: i64) -> Vec<Plan> {
    let Ok(v) = serde_json::from_str::<Value>(json) else { return vec![] };
    let Some(groups) = v.pointer("/command/data/groups").or_else(|| v.get("groups")).and_then(Value::as_array) else { return vec![] };
    let mut out = vec![];
    for (i, g) in groups.iter().enumerate() {
        let windows: Vec<Window> = g
            .get("buckets")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|b| {
                let left = num(b, &["remaining_fraction", "remainingFraction"])?;
                let long = match b.get("window").and_then(Value::as_str).unwrap_or_default() {
                    "weekly" => 7 * DAY,
                    "5h" => 5 * 3600,
                    _ => length(num(b, &["window_minutes", "windowDurationMins"])),
                };
                if long <= 0 {
                    return None;
                }
                Some(Window {
                    label: String::new(),
                    used: ((1.0 - left) * 100.0).clamp(0.0, 100.0) as f32,
                    resets_at: b.get("reset_time").or_else(|| b.get("resetTime")).and_then(moment).unwrap_or(0),
                    length: long,
                })
            })
            .collect();
        if windows.is_empty() {
            continue;
        }
        let group = g.get("name").and_then(Value::as_str).unwrap_or_default().trim();
        let stem = g.get("buckets").and_then(Value::as_array).and_then(|a| a.first()).and_then(|b| b.get("id")).and_then(Value::as_str).map(base).filter(|s| !s.is_empty());
        let stem = stem.unwrap_or_else(|| base(group));
        let maker = "Antigravity".to_string();
        out.push(Plan {
            id: format!("antigravity:{}", if stem.is_empty() { i.to_string() } else { stem }),
            name: if group.is_empty() { maker.clone() } else { format!("{maker} · {group}") },
            maker,
            windows,
            seen,
            spare: 0,
        });
    }
    out
}

/// The OpenCode Go plan as the console of opencode.ai reports it: the meters count in millionths
/// of a cent. The five-hour and weekly meters run between two known moments; the monthly one only
/// says when it resets, so it is as long as the term it belongs to.
pub fn opencode(json: &str, seen: i64) -> Option<Plan> {
    let v: Value = serde_json::from_str(json).ok()?;
    let access = v.get("access")?;
    let meters = access.get("meters")?;
    let meter = |name: &str, long: i64| {
        let m = meters.get(name)?;
        let (used, of) = (num(m, &["usedMicroCents"])?, num(m, &["limitMicroCents"])?);
        (of > 0.0).then(|| Window { label: String::new(), used: (used / of * 100.0).clamp(0.0, 100.0) as f32, resets_at: m.get("resetsAt").and_then(moment).unwrap_or(0), length: long })
    };
    let resets = meters.get("month").and_then(|m| m.get("resetsAt")).and_then(moment);
    let month = match (resets, access.get("startsAt").and_then(moment)) {
        (Some(end), Some(start)) if end > start => end - start,
        _ => 30 * DAY,
    };
    let windows: Vec<Window> = [meter("fiveHour", 5 * 3600), meter("week", 7 * DAY), meter("month", month)].into_iter().flatten().collect();
    if windows.is_empty() {
        return None;
    }
    let name = match v.get("product").and_then(Value::as_str) {
        Some("go-plus") => "OpenCode Go Plus",
        _ => "OpenCode Go",
    };
    Some(Plan { id: "opencode-go".into(), name: name.into(), maker: "OpenCode".into(), windows, seen, spare: 0 })
}

/// The Mistral budgets as api.mistral.ai reports them: the monthly Vibe allowance and the API
/// budget, each saying what share of it is used. They become two windows of one Mistral account.
pub fn mistral(json: &str, seen: i64) -> Option<Plan> {
    let v: Value = serde_json::from_str(json).ok()?;
    let budget = |key: &str, label: &str| {
        let b = v.get(key).filter(|b| b.is_object())?;
        let used = num(b, &["usage_percentage"]).or_else(|| b.pointer("/windows/0/usage_percentage").and_then(|x| x.as_f64()))?;
        let resets_at = b.get("reset_at").and_then(moment).or_else(|| b.pointer("/windows/0/resets_at").and_then(moment)).unwrap_or(0);
        Some(Window { label: label.into(), used: used.clamp(0.0, 100.0) as f32, resets_at, length: 30 * DAY })
    };
    let windows: Vec<Window> = [budget("vibe_budget", "Vibe"), budget("api_budget", "API")].into_iter().flatten().collect();
    (!windows.is_empty()).then(|| Plan { id: "mistral".into(), name: "Mistral".into(), maker: "Mistral".into(), windows, seen, spare: 0 })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn win(used: f32, resets_at: i64, length: i64) -> Window {
        Window { label: String::new(), used, resets_at, length }
    }
    #[test]
    fn reads_claude() {
        let p = claude(r#"{"model":{},"rate_limits":{"five_hour":{"used_percentage":34,"resets_at":1000},"seven_day":{"used_percentage":58.5,"resets_at":2000}}}"#, 5).unwrap();
        assert_eq!(p.windows, [win(34.0, 1000, 18000), win(58.5, 2000, 7 * DAY)]);
        assert_eq!(claude(r#"{"rate_limits":{}}"#, 0), None);
        assert_eq!(claude("nope", 0), None);
    }
    const APP: &str = r#"{"version":2,"samples":[{"t":100000000,"org":"a","u":{"fh":9,"sd":28}},{"t":101000000,"org":"a","u":{"fh":12,"sd":28}},{"t":99000000,"u":{}}]}"#;
    #[test]
    fn reads_the_claude_app() {
        let used = |now| claude_app(APP, now).unwrap().windows.iter().map(|w| w.used).collect::<Vec<_>>();
        let p = claude_app(APP, 101_000).unwrap();
        assert_eq!((p.id.as_str(), p.seen), ("claude", 101_000));
        assert_eq!(p.windows, [win(12.0, 0, 18000), win(28.0, 0, 7 * DAY)]);
        assert_eq!((used(101_000 + 17_999), used(101_000 + 18_000), used(101_000 + 7 * DAY)), (vec![12.0, 28.0], vec![0.0, 28.0], vec![0.0, 0.0]));
        for bad in ["", "[]", "{}", r#"{"samples":[]}"#, r#"{"samples":[{"t":1,"u":{}}]}"#, r#"{"samples":[{"t":"x","u":{"fh":1}}]}"#] {
            assert_eq!(claude_app(bad, 0), None, "{bad}");
        }
    }
    #[test]
    fn an_older_reading_can_know_when_it_starts_over() {
        let line = |resets: i64, seen| claude(&format!(r#"{{"rate_limits":{{"five_hour":{{"used_percentage":5,"resets_at":{resets}}}}}}}"#), seen).unwrap();
        let app = || claude_app(APP, 101_000).unwrap();
        for all in [vec![line(110_000, 95_000), app()], vec![app(), line(110_000, 95_000)]] {
            let m = merge(all);
            assert_eq!((m.len(), &m[0].windows[..]), (1, &[win(12.0, 110_000, 18000), win(28.0, 0, 7 * DAY)][..]));
        }
        assert_eq!(merge(vec![line(100_500, 95_000), app()])[0].windows[0].resets_at, 0, "that one was over before");
        assert_eq!(merge(vec![app(), line(120_000, 102_000)])[0].windows, [win(5.0, 120_000, 18000)], "a newer one counts whole");
    }
    #[test]
    fn reads_the_last_codex_line() {
        let f = "{\"payload\":{\"type\":\"token_count\",\"rate_limits\":{\"primary\":{\"used_percent\":10.0,\"window_minutes\":300,\"resets_at\":50}}}}\n{\"x\":1}\n{\"payload\":{\"rate_limits\":{\"primary\":{\"used_percent\":46.0,\"window_minutes\":300,\"resets_at\":99},\"secondary\":{\"used_percent\":61.0,\"window_minutes\":10080,\"resets_in_seconds\":10}}}}\nbroken rate_limits";
        assert_eq!(codex(f, 100).unwrap().windows, [win(46.0, 99, 18000), win(61.0, 110, 7 * DAY)]);
    }
    #[test]
    fn switching_accounts_waits_for_a_new_reading() {
        let line = r#"{"timestamp":90,"payload":{"type":"token_count","rate_limits":{"primary":{"used_percent":99,"resets_at":700}}}}"#;
        let files = [(130, line), (119, line)];
        let read = |s: &&str| Some(s.as_bytes().to_vec());
        assert_eq!(newest_codex(&files, None, read).unwrap().seen, 90);
        assert_eq!(newest_codex(&files, Some(100), read), None);
        assert_eq!(newest_codex(&files, Some(90), read), None);
        let missing = line.replace(r#""timestamp":90,"#, "");
        assert_eq!(newest_codex(&[(130, missing.as_str())], Some(100), read), None);
        let fresh =
            r#"{"timestamp":115,"type":"event_msg","payload":{"type":"token_count","rate_limits":{"primary":{"used_percent":53,"resets_at":700},"secondary":{"used_percent":8,"resets_at":800}}}}"#;
        let plan = newest_codex(&[(130, line), (119, fresh)], Some(100), read).unwrap();
        assert_eq!(plan.seen, 115);
        let ai = Ai::default();
        let left = |which| (ai.shown(plan.main(which, 120).unwrap().used / 100.0) * 100.0).round() as i32;
        assert_eq!((left(Number::Session), left(Number::Week)), (47, 92));
    }
    #[test]
    fn unrelated_session_events_are_not_usage_readings() {
        let quoted = r#"{"type":"response_item","payload":{"rate_limits":{"primary":{"used_percent":1,"resets_at":900}}}}"#;
        assert_eq!(codex(quoted, 135), None);
    }
    #[test]
    fn a_separate_limit_is_not_the_codex_plan() {
        let plan = r#"{"payload":{"rate_limits":{"limit_id":"codex","primary":{"used_percent":46,"resets_at":600}}}}"#;
        let other = r#"{"payload":{"rate_limits":{"limit_id":"codex_other","primary":{"used_percent":98,"resets_at":700}}}}"#;
        assert_eq!(codex(&format!("{plan}\n{other}"), 100).unwrap().windows, [win(46.0, 600, 18000)]);
        assert_eq!(codex(other, 100), None);
    }
    #[test]
    fn writing_to_a_session_does_not_refresh_its_limits() {
        let line = r#"{"timestamp":"1970-01-01T00:01:00.500Z","payload":{"rate_limits":{"primary":{"used_percent":80,"resets_in_seconds":30}}}}"#;
        let p = codex(line, 120).unwrap();
        assert_eq!(p.seen, 60);
        assert_eq!(p.windows, [win(80.0, 90, 18000)]);
        let files = [(120, Some(line.to_string())), (100, None), (80, Some(line.replace("01:00", "01:15"))), (70, None)];
        let newest = newest_codex(&files, None, |file| Some(file.as_ref()?.as_bytes().to_vec())).unwrap();
        assert_eq!((newest.seen, newest.windows[0].resets_at), (75, 105));
    }
    const T3: &str = r#"{"displayName":"Work","driver":"cursor","instanceId":"cursor_work","enabled":true,"auth":{"x":1},"usageLimits":{"checkedAt":"1970-01-02T00:00:10.500Z","windows":[
        {"id":"a","kind":"monthly","label":"Other Models","usedPercent":100,"resetsAt":"1970-01-03T01:00:00.000Z","windowDurationMins":44640},
        {"id":"t","kind":"monthly","label":"Overall","usedPercent":66.6,"resetsAt":"1970-01-03T01:00:00.000Z","windowDurationMins":44640}],"resetCredits":{"availableCount":2}}}"#;
    #[test]
    fn reads_t3_code() {
        let p = t3(T3).unwrap();
        assert_eq!((p.id.as_str(), p.name.as_str(), p.maker.as_str(), p.seen, p.spare), ("cursor_work", "Work", "Cursor", DAY + 10, 2));
        assert_eq!(p.windows[1], win(66.6, 2 * DAY + 3600, 44640 * 60));
        assert_eq!(p.main(Number::Fullest, 0).unwrap().used, 66.6, "one model being used up is not the whole plan");
        assert_eq!(t3(r#"{"driver":"claudeAgent","instanceId":"claudeAgent","usageLimits":{"windows":[{"label":"Weekly","usedPercent":3}]}}"#).unwrap().id, "claude");
        for bad in ["", "[]", "{}", r#"{"driver":"x","usageLimits":{"windows":[],"unavailable":{}}}"#, &T3.replace("true", "false")] {
            assert_eq!(t3(bad), None, "{bad}");
        }
    }
    #[test]
    fn reads_what_people_write() {
        let p = own(r#"[{"name":"Budget","windows":[{"label":"Tokens","used":5,"of":20,"resets_at":"1970-01-02","minutes":60}]},{"name":"empty","windows":[]},7]"#, "f", 9);
        assert_eq!((p.len(), p[0].id.as_str(), p[0].windows[0].used, p[0].windows[0].resets_at, p[0].seen), (1, "f#Budget", 25.0, DAY, 9));
        assert_eq!(own(r#"{"accounts":[{"name":"A","windows":[{"used":300}]}]}"#, "f", 0)[0].windows[0].used, 100.0);
        assert_eq!(own(T3, "f", 0)[0].id, "cursor_work");
        assert!(own("{", "f", 0).is_empty() && own("{}", "f", 0).is_empty());
    }
    const AGY: &str = r#"{"conversation_id":"","status":"SUCCESS","response":"…","command":{"name":"usage","data":{"description":"…","groups":[
        {"name":"Gemini Models","description":"Models within this group: …","buckets":[
            {"id":"gemini-weekly","name":"Weekly Limit Remaining","window":"weekly","remaining_fraction":0.97,"reset_time":"1970-01-12T00:00:00Z"},
            {"id":"gemini-5h","name":"Five Hour Limit Remaining","window":"5h","remaining_fraction":0.88,"reset_time":"1970-01-01T05:00:00Z"}]},
        {"name":"Claude and GPT models","buckets":[
            {"id":"3p-weekly","window":"weekly","remaining_fraction":1,"reset_time":"1970-01-01T00:00:00Z"},
            {"id":"3p-5h","window":"5h","remaining_fraction":1,"reset_time":"1970-01-01T00:00:00Z"}]}]}}}"#;
    #[test]
    fn reads_antigravity() {
        let p = antigravity(AGY, 5);
        assert_eq!(p.len(), 2);
        assert_eq!((p[0].id.as_str(), p[0].name.as_str(), p[0].maker.as_str(), p[0].seen), ("antigravity:gemini", "Antigravity · Gemini Models", "Antigravity", 5));
        assert_eq!(p[0].windows.len(), 2);
        assert_eq!((p[0].windows[0].resets_at, p[0].windows[0].length, p[0].windows[0].label.as_str()), (11 * DAY, 7 * DAY, ""));
        assert!((p[0].windows[0].used - 3.0).abs() < 0.001 && (p[0].windows[1].used - 12.0).abs() < 0.001);
        assert_eq!((p[0].windows[1].resets_at, p[0].windows[1].length), (5 * 3600, 5 * 3600));
        assert_eq!(p[0].main(Number::Fullest, 0).unwrap().length, 5 * 3600);
        assert_eq!((p[0].main(Number::Session, 0).unwrap().length, p[0].main(Number::Week, 0).unwrap().length), (5 * 3600, 7 * DAY));
        assert_eq!((p[1].id.as_str(), p[1].name.as_str(), p[1].windows.len(), p[1].windows[0].used, p[1].windows[0].resets_at), ("antigravity:3p", "Antigravity · Claude and GPT models", 2, 0.0, 0));
        let bare = AGY.replace("Gemini Models", "");
        assert_eq!(antigravity(&bare, 0)[0].name, "Antigravity");
        for bad in [
            "",
            "[]",
            "{}",
            r#"{"status":"ERROR"}"#,
            r#"{"command":{"data":{"groups":[{"name":"x","buckets":[]}]}}}"#,
            r#"{"command":{"data":{"groups":[{"name":"x","buckets":[{"window":"weekly"}]}]}}}"#,
        ] {
            assert!(antigravity(bad, 0).is_empty(), "{bad}");
        }
    }
    const OPENCODE: &str = r#"{"subscriberUserId":"acc_1","product":"go-plus","renewalProduct":"go-plus","billingMonths":1,"termEndsAt":"2026-12-29T13:58:45.000Z","paymentMethodKind":"link","access":{"startsAt":"2026-11-29T13:58:45.000Z","endsAt":"2026-12-29T13:58:45.000Z","meters":{
        "fiveHour":{"startsAt":"2026-12-25T09:47:05.000Z","resetsAt":"2026-12-25T14:47:05.000Z","limitMicroCents":"4800000000","usedMicroCents":"117518730"},
        "week":{"startsAt":"2026-12-21T00:00:00.000Z","resetsAt":"2026-12-28T00:00:00.000Z","limitMicroCents":"12000000000","usedMicroCents":"4818363662"},
        "month":{"resetsAt":"2026-12-29T13:58:45.000Z","limitMicroCents":"24000000000","usedMicroCents":"17122219477"}}}}"#;
    #[test]
    fn reads_opencode() {
        let p = opencode(OPENCODE, 7).unwrap();
        assert_eq!((p.id.as_str(), p.name.as_str(), p.maker.as_str(), p.seen, p.spare), ("opencode-go", "OpenCode Go Plus", "OpenCode", 7, 0));
        assert_eq!(p.windows.iter().map(|w| w.length).collect::<Vec<_>>(), [5 * 3600, 7 * DAY, 30 * DAY]);
        for (w, used) in p.windows.iter().zip([2.4483, 40.1530, 71.3426]) {
            assert!((w.used - used).abs() < 0.001, "{} vs {used}", w.used);
            assert!(w.label.is_empty());
        }
        let at = |d: i64, h: i64, m: i64, s: i64| d * DAY + h * 3600 + m * 60 + s;
        let (d25, d28, d29) = (Date::new(2026, 12, 25).days(), Date::new(2026, 12, 28).days(), Date::new(2026, 12, 29).days());
        assert_eq!([p.windows[0].resets_at, p.windows[1].resets_at, p.windows[2].resets_at], [at(d25, 14, 47, 5), at(d28, 0, 0, 0), at(d29, 13, 58, 45)]);
        assert_eq!((p.main(Number::Fullest, 0).unwrap().length, p.main(Number::Session, 0).unwrap().length, p.main(Number::Week, 0).unwrap().length), (30 * DAY, 5 * 3600, 7 * DAY));
        assert_eq!(opencode(&OPENCODE.replace("go-plus", "go"), 0).unwrap().name, "OpenCode Go");
        assert_eq!(opencode(&OPENCODE.replace("17122219477", "99999999999"), 0).unwrap().windows[2].used, 100.0);
        for bad in ["", "{}", r#"{"access":{}}"#, r#"{"access":{"meters":{}}}"#, r#"{"access":{"meters":{"week":{"limitMicroCents":"0","usedMicroCents":"5"}}}}"#] {
            assert_eq!(opencode(bad, 0), None, "{bad}");
        }
    }
    const MISTRAL: &str = r#"{"vibe_budget":{"usage_percentage":100.0,"initial_budget":255.0,"included":true,"currency":"EUR","reset_at":"2027-01-01T00:00:00Z","payg_enabled":false,"windows":[{"name":"month","counts_for":"customer","amount":255.0,"used":255.0,"usage_percentage":100.0,"included":true,"resets_at":"2027-01-01T00:00:00Z"}]},"api_budget":{"usage_percentage":1.0478217466666666,"initial_budget":25.5,"included":true,"currency":"EUR","reset_at":"2027-01-01T00:00:00Z","payg_enabled":false,"windows":[{"name":"month","counts_for":"customer","amount":25.5,"used":0.2671945454,"usage_percentage":1.0478217466666666,"included":true,"resets_at":"2027-01-01T00:00:00Z"}]},"merged":false,"usage_percentage":1.0478217466666666,"initial_budget":25.5,"currency":"EUR","reset_at":"2027-01-01T00:00:00Z"}"#;
    #[test]
    fn reads_mistral() {
        let p = mistral(MISTRAL, 9).unwrap();
        assert_eq!((p.id.as_str(), p.name.as_str(), p.maker.as_str(), p.seen, p.spare), ("mistral", "Mistral", "Mistral", 9, 0));
        assert_eq!(p.windows.len(), 2);
        assert_eq!((p.windows[0].label.as_str(), p.windows[1].label.as_str()), ("Vibe", "API"));
        assert_eq!(p.windows[0].used, 100.0);
        assert!((p.windows[1].used - 1.0478).abs() < 0.001);
        let jan1 = Date::new(2027, 1, 1).days() * DAY;
        assert_eq!([p.windows[0].resets_at, p.windows[1].resets_at], [jan1, jan1]);
        assert_eq!(p.windows.iter().map(|w| w.length).collect::<Vec<_>>(), [30 * DAY, 30 * DAY]);
        assert_eq!((p.main(Number::Fullest, 0).unwrap().label.as_str(), p.main(Number::Session, 0).unwrap().label.as_str(), p.main(Number::Week, 0).unwrap().label.as_str()), ("Vibe", "Vibe", "Vibe"));
        assert_eq!(mistral(r#"{"vibe_budget":{"usage_percentage":42.5,"reset_at":"2027-01-01T00:00:00Z"}}"#, 0).unwrap().windows.len(), 1);
        let p = mistral(r#"{"api_budget":{"windows":[{"usage_percentage":7.5,"resets_at":"2027-01-01T00:00:00Z"}]}}"#, 0).unwrap();
        assert_eq!((p.windows[0].label.as_str(), p.windows[0].used), ("API", 7.5));
        for bad in ["", "{}", r#"{"vibe_budget":null,"api_budget":null}"#, r#"{"merged":true,"usage_percentage":5}"#] {
            assert_eq!(mistral(bad, 0), None, "{bad}");
        }
    }
    #[test]
    fn knows_moments() {
        let m = |s: &str| moment(&Value::String(s.into()));
        assert_eq!(m("1970-01-01T02:00:00+02:00"), Some(0));
        assert_eq!(m("1970-01-01T00:00:05.250Z"), Some(5));
        assert_eq!(moment(&serde_json::json!(1_700_000_000_000i64)), Some(1_700_000_000));
        assert_eq!((m("soon"), m("1970-01-01T"), m("ąęśćżźółnń")), (None, None, None));
    }
    #[test]
    fn the_newest_reading_counts() {
        let p = |id: &str, seen| Plan { id: id.into(), seen, ..Default::default() };
        let m = merge(vec![p("a", 1), p("b", 5), p("a", 3), p("b", 2)]);
        assert_eq!(m.iter().map(|p| (p.id.as_str(), p.seen)).collect::<Vec<_>>(), [("a", 3), ("b", 5)]);
    }
    #[test]
    fn one_account_of_each_service_is_on_the_bar() {
        let p = |id: &str, maker: &str| Plan { id: id.into(), maker: maker.into(), ..Default::default() };
        let all = [p("a", "A"), p("a2", "A"), p("b", "B"), p("c", "C"), p("d", "D")];
        let mut cfg = Ai::default();
        assert_eq!(seats(&cfg, &all), [Seat::Bar, Seat::Panel, Seat::Bar, Seat::Bar, Seat::Panel]);
        cfg.accounts = [("a".to_string(), Seat::Hidden), ("a2".to_string(), Seat::Bar)].into();
        assert_eq!(seats(&cfg, &all)[..2], [Seat::Hidden, Seat::Bar]);
    }
    #[test]
    fn predicts() {
        let w = win(80.0, 18000, 18000);
        assert!(w.runs_out(9000).is_some_and(|s| (s - 2250).abs() < 3));
        assert_eq!((w.current(18000).used, win(80.0, 0, 0).current(5).used), (0.0, 80.0));
        assert_eq!((w.gone(9000), w.gone(-1), w.gone(18000)), (Some(0.5), None, None));
        assert_eq!((win(30.0, 7 * DAY, 7 * DAY).runs_out(5 * DAY), win(9.0, 18000, 18000).runs_out(10), win(50.0, 0, 0).runs_out(5)), (None, None, None));
    }
    #[test]
    fn codex_keeps_usage_without_reset_time() {
        let older = r#"{"payload":{"rate_limits":{"primary":{"used_percent":12,"resets_at":400},"secondary":{"used_percent":22,"resets_at":800}}}}"#;
        let latest = r#"{"payload":{"rate_limits":{"primary":{"used_percent":91,"window_minutes":300,"resets_at":null},"secondary":{"used_percent":53,"window_minutes":10080,"resets_at":900}}}}"#;
        let plan = codex(&format!("{older}\n{latest}"), 100).unwrap();
        assert_eq!(plan.windows, [win(91.0, 0, 18000), win(53.0, 900, 7 * DAY)]);
        assert_eq!(plan.windows[0].current(1000).used, 91.0);
        assert_eq!(plan.windows[0].runs_out(100), None);
    }
    #[test]
    fn says_it_once() {
        assert_eq!([turn(89.0, 91.0), turn(91.0, 95.0), turn(95.0, 89.0), turn(95.0, 0.0), turn(0.0, 10.0)], [Some(Turn::NearlyOut), None, None, Some(Turn::Fresh), None]);
    }
}
