//! Quick rating asked for from a phone. The server can't look at photos closely itself (that
//! needs Develop's full rendering), so it holds each request for a computer running Develop
//! that has joined it: the computer asks for the next request (`/v1/cull/next`), does the work
//! on its own copy of the library, writes the stars into the photos' edit files, and reports
//! back (`/v1/cull/report`). The phone sees the stars in the next folder listing.
//!
//! - `POST /v1/cull {paths, checks, strictness, dry_run}`: with `dry_run`, waits for the counts
//!   (`{count, per_check, looked_at, total}`; when the computer has not finished in time,
//!   `partial: true` with the counts so far, and asking again continues where it got to).
//!   Without, answers `{job}` at once and the computer adds the stars.
//! - `POST /v1/cull/undo {job}`: takes back the stars that run added; answers `{ok, job}`, the
//!   undo's own job, to follow like any other.
//! - `GET /v1/cull/status?job=<id>`: how a job is getting on, for a progress bar:
//!   `{job, kind, state, looked_at, total, computer_on, result}`, where `state` is "waiting" (no
//!   computer has taken it yet), "working" or "done", and `result` holds the counts so far (the
//!   final ones when done). 404 once the job is forgotten (a day after it was asked for, or after
//!   the server restarts).
//! - 503 when no computer that can do Quick rating is on.

use serde_json::{json, Value};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

/// The checks a phone may ask for (see Develop's quick.rs).
pub const CHECKS: [&str; 5] = ["focus", "exposure", "eyes", "burst", "edge"];

/// A computer that asked for work within this long counts as on.
const ON_WITHIN: Duration = Duration::from_secs(90);
/// How long a dry run waits for its counts before answering with what there is (phones wait
/// two minutes for an answer).
const DRY_WAIT: Duration = Duration::from_secs(100);
/// A request taken but not finished in this long is handed out again.
const RETAKE_AFTER: Duration = Duration::from_secs(30 * 60);
/// The computer that took a request asks for work again only when it has nothing under way: when
/// it wasn't finished then, and nothing was heard of it for this long, it was lost (Develop was
/// closed meanwhile, for example) and is handed out again. (While at it, it tells how far it is every
/// few seconds.)
const LOST_AFTER: Duration = Duration::from_secs(15);
/// Finished requests are forgotten after this long.
const KEEP: Duration = Duration::from_secs(24 * 3600);

struct Request {
    id: String,
    /// "dry", "run" or "undo".
    kind: &'static str,
    ask: Value,
    taken: Option<Instant>,
    /// The computer that took it.
    by: String,
    result: Option<Value>,
    done: bool,
    made: Instant,
}

#[derive(Default)]
struct State {
    requests: Vec<Request>,
    next: u64,
    /// When a computer last asked for work.
    seen: Option<Instant>,
    /// The checks each computer said it can run (by computer name), when it last asked for work.
    can: std::collections::HashMap<String, Vec<String>>,
}

#[derive(Default)]
pub struct Culls {
    state: Mutex<State>,
    signal: Condvar,
}

pub enum Answer {
    Json(u16, Value),
}

fn err(code: u16, e: &str) -> Answer {
    Answer::Json(code, json!({ "error": e }))
}

impl Culls {
    fn on(st: &State) -> bool {
        st.seen.is_some_and(|t| t.elapsed() < ON_WITHIN)
    }

    fn tidy(st: &mut State) {
        st.requests.retain(|r| r.made.elapsed() < KEEP);
    }

    fn add(&self, st: &mut State, kind: &'static str, ask: Value) -> String {
        st.next += 1;
        let id = format!("q{}-{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()), st.next);
        st.requests.push(Request { id: id.clone(), kind, ask, taken: None, by: String::new(), result: None, done: false, made: Instant::now() });
        self.signal.notify_all();
        id
    }

    /// A phone's `POST /v1/cull`. `allowed` says whether the phone may see a photo.
    pub fn ask(&self, body: &[u8], allowed: &dyn Fn(&str) -> bool) -> Answer {
        let v: Value = serde_json::from_slice(body).unwrap_or_default();
        let paths: Vec<String> = v["paths"].as_array().into_iter().flatten().filter_map(|p| p.as_str()).map(|p| p.trim_start_matches(['/', '\\']).to_owned()).collect();
        if paths.is_empty() {
            return err(400, "no photos given");
        }
        if paths.iter().any(|p| p.split(['/', '\\']).any(|part| part == ".." || part.contains(':')) || !allowed(p)) {
            return err(404, "no such photo");
        }
        let checks: Vec<&str> = v["checks"].as_array().into_iter().flatten().filter_map(|c| c.as_str()).filter(|c| CHECKS.contains(c)).collect();
        if checks.is_empty() {
            return err(400, "no checks given");
        }
        let strictness = match v["strictness"].as_str() {
            Some(s @ ("relaxed" | "strict")) => s,
            _ => "normal",
        };
        let dry = v["dry_run"].as_bool().unwrap_or(false);
        let ask = json!({ "paths": paths, "checks": checks, "strictness": strictness });
        let mut st = self.state.lock().unwrap();
        Self::tidy(&mut st);
        if !Self::on(&st) {
            return err(503, "no computer running Develop is on to do Quick rating");
        }
        if !dry {
            let id = self.add(&mut st, "run", ask);
            return Answer::Json(200, json!({ "job": id }));
        }
        // The same dry run asked again (for example after a partial answer) continues the one
        // under way instead of starting over.
        let id = match st.requests.iter().find(|r| r.kind == "dry" && !r.done && r.ask == ask) {
            Some(r) => r.id.clone(),
            None => self.add(&mut st, "dry", ask),
        };
        let until = Instant::now() + DRY_WAIT;
        loop {
            let Some(r) = st.requests.iter().find(|r| r.id == id) else { return err(500, "the request was lost") };
            if r.done {
                return Answer::Json(200, r.result.clone().unwrap_or_else(|| json!({ "count": 0, "per_check": {} })));
            }
            let now = Instant::now();
            if now >= until || !Self::on(&st) {
                let mut so_far = r.result.clone().unwrap_or_else(|| json!({ "count": 0, "per_check": {}, "looked_at": 0 }));
                so_far["partial"] = json!(true);
                return Answer::Json(200, so_far);
            }
            st = self.signal.wait_timeout(st, until - now).unwrap().0;
        }
    }

    /// A phone's `POST /v1/cull/undo`.
    pub fn undo(&self, body: &[u8]) -> Answer {
        let v: Value = serde_json::from_slice(body).unwrap_or_default();
        let job = v["job"].as_str().unwrap_or("");
        let mut st = self.state.lock().unwrap();
        if !st.requests.iter().any(|r| r.kind == "run" && r.id == job) {
            return err(404, "no such Quick rating");
        }
        if !Self::on(&st) {
            return err(503, "no computer running Develop is on to do Quick rating");
        }
        let id = self.add(&mut st, "undo", json!({ "undo": job }));
        Answer::Json(200, json!({ "ok": true, "job": id }))
    }

    /// A phone's `GET /v1/cull/status?job=<id>`.
    pub fn status(&self, job: &str) -> Answer {
        let st = self.state.lock().unwrap();
        let Some(r) = st.requests.iter().find(|r| r.id == job) else { return err(404, "no such Quick rating") };
        let state = if r.done {
            "done"
        } else if r.taken.is_some() {
            "working"
        } else {
            "waiting"
        };
        let result = r.result.clone().unwrap_or(Value::Null);
        let n = |k: &str| result.get(k).and_then(Value::as_u64);
        // Before the computer has said how many, the photos asked for (an undo has none).
        let asked = r.ask["paths"].as_array().map_or(0, |a| a.len() as u64);
        let total = n("total").unwrap_or(asked);
        let looked_at = if r.done { n("looked_at").unwrap_or(total) } else { n("looked_at").unwrap_or(0) };
        Answer::Json(200, json!({ "job": r.id, "kind": r.kind, "state": state, "looked_at": looked_at, "total": total, "computer_on": Self::on(&st), "result": result }))
    }

    /// A computer's `GET /v1/cull/next`: the next request, waiting up to `wait` for one.
    /// The checks this server's computers can run, in the usual order (for `/v1/hello`). Before
    /// any computer has said (or a Develop too old to say), all but eyes, which needs a model
    /// that older copies of Develop don't have.
    pub fn checks(&self) -> Vec<&'static str> {
        let st = self.state.lock().unwrap();
        if st.can.is_empty() {
            return CHECKS.iter().copied().filter(|c| *c != "eyes").collect();
        }
        CHECKS.iter().copied().filter(|c| st.can.values().any(|v| v.iter().any(|x| x == c))).collect()
    }

    /// A computer asks for work. `checks` is what it said it can run (comma list), if it said.
    /// `still`: whether its key is still good. One that joined anew meanwhile (Develop's window took
    /// over from its icon, say) asks again with its new key, and what it asked before gets nothing.
    pub fn next(&self, wait: Duration, helper: &str, checks: Option<&str>, still: &dyn Fn() -> bool) -> Answer {
        let until = Instant::now() + wait.min(Duration::from_secs(60));
        let mut st = self.state.lock().unwrap();
        let can: Vec<String> = match checks {
            Some(list) => list.split(',').map(|c| c.trim().to_owned()).filter(|c| CHECKS.contains(&c.as_str())).collect(),
            None => CHECKS.iter().filter(|c| **c != "eyes").map(|c| c.to_string()).collect(),
        };
        st.can.insert(helper.to_owned(), can);
        loop {
            if !still() {
                return Answer::Json(200, json!({}));
            }
            st.seen = Some(Instant::now());
            let free = st.requests.iter_mut().find(|r| !r.done && r.taken.map_or(true, |t| t.elapsed() > if !helper.is_empty() && r.by == helper { LOST_AFTER } else { RETAKE_AFTER }));
            if let Some(r) = free {
                r.taken = Some(Instant::now());
                r.by = helper.to_owned();
                let mut out = r.ask.clone();
                out["job"] = json!(r.id);
                out["kind"] = json!(r.kind);
                return Answer::Json(200, out);
            }
            let now = Instant::now();
            if now >= until {
                return Answer::Json(200, json!({}));
            }
            // (Not until the end in one go: one may be lost meanwhile.)
            st = self.signal.wait_timeout(st, (until - now).min(Duration::from_secs(2))).unwrap().0;
        }
    }

    /// A computer's `POST /v1/cull/report {job, result, done}`.
    pub fn report(&self, body: &[u8]) -> Answer {
        let v: Value = serde_json::from_slice(body).unwrap_or_default();
        let job = v["job"].as_str().unwrap_or("");
        let mut st = self.state.lock().unwrap();
        st.seen = Some(Instant::now());
        let Some(r) = st.requests.iter_mut().find(|r| r.id == job) else { return err(404, "no such Quick rating") };
        // Progress that arrives after the end, on its own way here, changes nothing.
        if r.done {
            return Answer::Json(200, json!({ "ok": true }));
        }
        r.result = Some(v["result"].clone());
        r.taken = Some(Instant::now());
        if v["done"].as_bool().unwrap_or(false) {
            r.done = true;
        }
        self.signal.notify_all();
        Answer::Json(200, json!({ "ok": true }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(a: Answer) -> (u16, Value) {
        let Answer::Json(c, v) = a;
        (c, v)
    }

    #[test]
    fn status_follows_a_job_to_the_end() {
        let c = Culls::default();
        c.state.lock().unwrap().seen = Some(Instant::now());
        let (_, v) = answer(c.ask(json!({ "paths": ["a.ARW", "b.ARW"], "checks": ["focus"] }).to_string().as_bytes(), &|_| true));
        let job = v["job"].as_str().unwrap().to_owned();
        let (code, s) = answer(c.status(&job));
        assert_eq!((code, s["state"].as_str(), s["total"].as_u64(), s["looked_at"].as_u64()), (200, Some("waiting"), Some(2), Some(0)));
        let _ = c.next(Duration::from_millis(10), "pc", None, &|| true);
        c.report(json!({ "job": job, "result": { "looked_at": 1, "total": 2 }, "done": false }).to_string().as_bytes());
        let (_, s) = answer(c.status(&job));
        assert_eq!((s["state"].as_str(), s["looked_at"].as_u64()), (Some("working"), Some(1)));
        c.report(json!({ "job": job, "result": { "count": 2, "looked_at": 2, "total": 2 }, "done": true }).to_string().as_bytes());
        let (_, s) = answer(c.status(&job));
        assert_eq!((s["state"].as_str(), s["result"]["count"].as_u64()), (Some("done"), Some(2)));
        // Undo answers with its own job, followed the same way.
        let (_, u) = answer(c.undo(json!({ "job": job }).to_string().as_bytes()));
        let (code, s) = answer(c.status(u["job"].as_str().unwrap()));
        assert_eq!((code, s["kind"].as_str(), s["state"].as_str()), (200, Some("undo"), Some("waiting")));
        assert_eq!(answer(c.status("nope")).0, 404);
    }

    #[test]
    fn a_lost_request_is_handed_out_again() {
        let c = Culls::default();
        c.state.lock().unwrap().seen = Some(Instant::now());
        c.ask(json!({ "paths": ["a.ARW"], "checks": ["focus"] }).to_string().as_bytes(), &|_| true);
        let got = |helper: &str| answer(c.next(Duration::ZERO, helper, None, &|| true)).1["job"].as_str().map(str::to_owned);
        let job = got("pc").unwrap();
        assert_eq!(got("pc"), None, "just taken");
        let Some(long_ago) = Instant::now().checked_sub(LOST_AFTER + Duration::from_secs(1)) else { return };
        c.state.lock().unwrap().requests[0].taken = Some(long_ago);
        assert_eq!(got("other"), None, "the one that has it may still be at it");
        assert_eq!(got("pc"), Some(job.clone()));
        c.report(json!({ "job": job, "result": { "count": 1 }, "done": true }).to_string().as_bytes());
        c.report(json!({ "job": job, "result": { "count": 0 }, "done": false }).to_string().as_bytes());
        assert_eq!(answer(c.status(&job)).1["result"]["count"], json!(1));
        assert_eq!(got("pc"), None);
    }

    #[test]
    fn a_computer_that_joined_anew_gets_nothing_on_its_old_question() {
        let c = Culls::default();
        c.state.lock().unwrap().seen = Some(Instant::now());
        c.ask(json!({ "paths": ["a.ARW"], "checks": ["focus"] }).to_string().as_bytes(), &|_| true);
        assert_eq!(answer(c.next(Duration::from_secs(5), "pc", None, &|| false)).1, json!({}));
        assert!(answer(c.next(Duration::ZERO, "pc", None, &|| true)).1["job"].is_string());
    }

    #[test]
    fn hello_lists_what_the_computers_can_check() {
        let c = Culls::default();
        assert_eq!(c.checks(), vec!["focus", "exposure", "burst", "edge"]);
        let _ = c.next(Duration::from_millis(0), "pc", Some("focus,exposure,eyes,burst,edge"), &|| true);
        assert_eq!(c.checks(), CHECKS.to_vec());
    }

    #[test]
    fn needs_a_computer_and_hands_the_request_over() {
        let c = Culls::default();
        let body = json!({ "paths": ["2026/a.ARW"], "checks": ["focus"], "dry_run": false }).to_string();
        assert_eq!(answer(c.ask(body.as_bytes(), &|_| true)).0, 503);
        assert_eq!(answer(c.next(Duration::ZERO, "pc", None, &|| true)).1, json!({}));
        let (code, v) = answer(c.ask(body.as_bytes(), &|_| true));
        assert_eq!(code, 200);
        let job = v["job"].as_str().unwrap().to_owned();
        let (_, got) = answer(c.next(Duration::ZERO, "pc", None, &|| true));
        assert_eq!(got["job"], json!(job));
        assert_eq!(got["kind"], json!("run"));
        assert_eq!(got["strictness"], json!("normal"));
        assert_eq!(answer(c.report(json!({ "job": job, "result": { "count": 1 }, "done": true }).to_string().as_bytes())).0, 200);
        assert_eq!(answer(c.undo(json!({ "job": job }).to_string().as_bytes())).0, 200);
        assert_eq!(answer(c.next(Duration::ZERO, "pc", None, &|| true)).1["undo"], json!(job));
        assert_eq!(answer(c.undo(json!({ "job": "nope" }).to_string().as_bytes())).0, 404);
    }

    #[test]
    fn a_dry_run_waits_for_the_counts() {
        let c = std::sync::Arc::new(Culls::default());
        answer(c.next(Duration::ZERO, "pc", None, &|| true));
        let worker = {
            let c = c.clone();
            std::thread::spawn(move || {
                let (_, got) = answer(c.next(Duration::from_secs(5), "pc", None, &|| true));
                let job = got["job"].as_str().unwrap().to_owned();
                c.report(json!({ "job": job, "result": { "count": 2, "per_check": { "focus": 2 } }, "done": true }).to_string().as_bytes());
            })
        };
        let body = json!({ "paths": ["a.ARW", "b.ARW"], "checks": ["focus", "nonsense"], "dry_run": true }).to_string();
        let (code, v) = answer(c.ask(body.as_bytes(), &|_| true));
        worker.join().unwrap();
        assert_eq!((code, v["count"].as_u64()), (200, Some(2)));
    }

    #[test]
    fn photos_the_phone_may_not_see_are_refused() {
        let c = Culls::default();
        answer(c.next(Duration::ZERO, "pc", None, &|| true));
        let body = json!({ "paths": ["../x.ARW"], "checks": ["focus"] }).to_string();
        assert_eq!(answer(c.ask(body.as_bytes(), &|_| true)).0, 404);
        let body = json!({ "paths": ["hidden/x.ARW"], "checks": ["focus"] }).to_string();
        assert_eq!(answer(c.ask(body.as_bytes(), &|p| !p.starts_with("hidden")), ).0, 404);
    }
}
