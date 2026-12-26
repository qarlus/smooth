//! What the agents of T3 Code are doing, worked out from its own records.
use crate::config::Agents;
use serde_json::Value;

/// One thread the way T3 Code keeps it. What does not apply is empty.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    pub id: String,
    pub title: String,
    pub project: String,
    /// The thread that started this one to do a part of its work.
    pub parent: String,
    /// The last run that has begun, and how it is going.
    pub run: String,
    pub status: String,
    /// Another message is waiting for its turn.
    pub queued: bool,
    /// What kind of answer it asks for.
    pub request: String,
    /// Work that goes on after the run, as JSON.
    pub background: String,
    /// When something last happened in it.
    pub moved: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Stopped by the user, or never started.
    Idle,
    Working,
    /// It has asked something.
    Question,
    /// It wants to do something it may not do by itself.
    Approval,
    Done,
    Failed,
}
impl Phase {
    /// Nothing happens until the user does something.
    pub fn waits(self) -> bool {
        matches!(self, Phase::Question | Phase::Approval)
    }
    pub fn wanted(self, by: Agents) -> bool {
        match by {
            Agents::Off => false,
            Agents::Needed => self.waits() || self == Phase::Failed,
            Agents::All => self.waits() || matches!(self, Phase::Failed | Phase::Done),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Agent {
    /// The link that opens the thread, which is another one on each computer.
    pub id: String,
    pub title: String,
    pub project: String,
    pub run: String,
    pub phase: Phase,
    /// The server it is on. Empty for this computer.
    pub place: String,
    pub moved: i64,
}

/// The address that shows a thread in T3 Code, whichever of the user's computers it is on.
pub fn link(env: &str, thread: &str) -> String {
    let e = crate::search::encode;
    format!("t3code://threads/{}/{}", e(env), e(thread))
}
/// Where something may lead to: a page, or a thread in one of the ways T3 Code writes that down. A thread on its own is one of
/// this computer, which T3 Code calls `own`.
pub fn target(s: &str, own: &str) -> Option<String> {
    let s = s.trim();
    let plain = |t: &str| !t.is_empty() && t.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.~%".contains(&b));
    if s.len() > 2000 || s.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    if let Some(t) = s.strip_prefix("t3code://threads/").or_else(|| s.strip_prefix("t3-thread://v2/")) {
        return t.split_once('/').filter(|(e, t)| plain(e) && plain(t)).map(|(e, t)| format!("t3code://threads/{e}/{t}"));
    }
    if s.strip_prefix("https://").is_some_and(|r| !r.is_empty()) {
        return Some(s.into());
    }
    (plain(s) && !own.is_empty()).then(|| link(own, s))
}

/// The same rules T3 Code itself goes by.
fn phase(r: &Row) -> Phase {
    match r.request.as_str() {
        "user_input" => return Phase::Question,
        "" | "auth_refresh" => {}
        _ => return Phase::Approval,
    }
    let tasks = serde_json::from_str::<Value>(&r.background).ok();
    let tasks = tasks.as_ref().and_then(Value::as_array).map_or(&[][..], |a| a);
    let is = |t: &Value, k: &str| t[k].as_bool() == Some(true);
    if tasks.iter().any(|t| is(t, "needsUserAction")) {
        return Phase::Question;
    }
    // A command left running does not keep a thread from being done, a helper does.
    let more = r.queued || tasks.iter().any(|t| is(t, "awaited") || matches!(t["kind"].as_str(), Some("subagent" | "background_task")));
    match r.status.as_str() {
        "preparing" | "starting" | "running" | "waiting" => Phase::Working,
        "completed" if more => Phase::Working,
        "completed" => Phase::Done,
        "failed" => Phase::Failed,
        _ => Phase::Idle,
    }
}

/// Those that wait for the user, then those at work, then the rest, each in the order they came.
pub fn sorted(all: &[Agent]) -> Vec<&Agent> {
    let mut v: Vec<_> = all.iter().collect();
    v.sort_by_key(|a| match a.phase {
        p if p.waits() => 0,
        Phase::Working => 1,
        _ => 2,
    });
    v
}

/// The threads the user has started. When a helper of one of them waits, the thread does. `env` is what T3 Code calls the
/// computer they are on, `place` what the user calls it.
pub fn agents(rows: &[Row], env: &str, place: &str) -> Vec<Agent> {
    let agent = |r: &Row| Agent { id: link(env, &r.id), title: r.title.trim().into(), project: r.project.clone(), run: r.run.clone(), phase: phase(r), place: place.into(), moved: r.moved };
    let mut out: Vec<Agent> = rows.iter().filter(|r| r.parent.is_empty()).map(agent).collect();
    for r in rows.iter().filter(|r| !r.parent.is_empty()) {
        let asks = phase(r);
        if !asks.waits() {
            continue;
        }
        let mut top = r;
        // Helpers can have helpers. Not more often than there are rows, whatever is written there.
        for _ in 0..rows.len() {
            match rows.iter().find(|p| p.id == top.parent) {
                Some(p) => top = p,
                None => break,
            }
        }
        if let Some(a) = out.iter_mut().find(|a| a.id == link(env, &top.id) && a.phase == Phase::Working) {
            a.phase = asks;
        }
    }
    out
}

/// What the user may want to hear about since the last look. A thread seen for the first time is no news:
/// it has only been renamed or opened again.
pub fn news<'a>(was: &[Agent], now: &'a [Agent]) -> Vec<&'a Agent> {
    now.iter()
        .filter(|a| {
            let before = was.iter().find(|b| b.id == a.id);
            match a.phase {
                Phase::Idle | Phase::Working => false,
                Phase::Question | Phase::Approval => before.is_none_or(|b| b.phase != a.phase),
                Phase::Done | Phase::Failed => before.is_some_and(|b| b.run != a.run || b.phase == Phase::Working || b.phase.waits()),
            }
        })
        .collect()
}

/// The threads of all computers, the latest first.
pub fn together<'a>(all: impl Iterator<Item = &'a Agent>) -> Vec<Agent> {
    let mut v: Vec<Agent> = all.cloned().collect();
    v.sort_by_key(|a| -a.moved);
    // That they moved is no difference anybody sees.
    v.iter_mut().for_each(|a| a.moved = 0);
    v
}
/// What is left to tell of news that were held back: not what has gone on since. What matters most comes first.
pub fn still<'a>(held: &[Agent], now: &'a [Agent]) -> Vec<&'a Agent> {
    let mut v: Vec<_> = now.iter().filter(|a| held.iter().any(|h| h.id == a.id && h.run == a.run && h.phase == a.phase)).collect();
    v.sort_by_key(|a| (!a.phase.waits(), a.phase != Phase::Failed));
    v
}

#[cfg(test)]
mod tests {
    use super::{agents as all_agents, *};
    fn agents(rows: &[Row]) -> Vec<Agent> {
        all_agents(rows, "e", "")
    }
    fn row(id: &str, status: &str) -> Row {
        Row { id: id.into(), title: format!("{id} "), run: "1".into(), status: status.into(), ..Default::default() }
    }
    fn one(r: Row) -> Phase {
        agents(&[r])[0].phase
    }
    #[test]
    fn each_state_has_its_meaning() {
        for (s, p) in [("running", Phase::Working), ("waiting", Phase::Working), ("completed", Phase::Done), ("failed", Phase::Failed), ("interrupted", Phase::Idle), ("", Phase::Idle)] {
            assert_eq!(one(row("a", s)), p, "{s}");
        }
        assert_eq!(one(Row { request: "user_input".into(), ..row("a", "running") }), Phase::Question);
        assert_eq!(one(Row { request: "command".into(), ..row("a", "running") }), Phase::Approval);
        assert_eq!(one(Row { request: "auth_refresh".into(), ..row("a", "running") }), Phase::Working);
    }
    #[test]
    fn it_is_not_done_while_something_goes_on() {
        let with = |b: &str| one(Row { background: b.into(), ..row("a", "completed") });
        assert_eq!(one(Row { queued: true, ..row("a", "completed") }), Phase::Working);
        assert_eq!(with(r#"[{"taskId":"x","kind":"subagent"}]"#), Phase::Working);
        assert_eq!(with(r#"[{"taskId":"x","kind":"command","awaited":true}]"#), Phase::Working);
        assert_eq!(with(r#"[{"taskId":"x","kind":"command","needsUserAction":true}]"#), Phase::Question);
        for quiet in [r#"[{"taskId":"x","kind":"command"}]"#, "[]", "null", "", "{", r#"{"kind":"subagent"}"#] {
            assert_eq!(with(quiet), Phase::Done, "{quiet}");
        }
    }
    #[test]
    fn a_helper_speaks_through_its_thread() {
        let asks = Row { parent: "b".into(), request: "command".into(), ..row("c", "running") };
        let v = agents(&[row("a", "running"), Row { parent: "a".into(), ..row("b", "running") }, asks.clone()]);
        assert_eq!((v.len(), v[0].phase, v[0].title.as_str()), (1, Phase::Approval, "a"));
        // One that goes in circles.
        assert!(agents(&[Row { parent: "c".into(), ..row("b", "running") }, asks]).is_empty());
    }
    #[test]
    fn who_waits_comes_first() {
        let asks = Row { request: "command".into(), ..row("c", "running") };
        let all = agents(&[row("a", "completed"), row("b", "running"), asks, row("d", "failed")]);
        assert_eq!(sorted(&all).iter().map(|a| &a.id[a.id.len() - 1..]).collect::<String>(), "cbad");
    }
    #[test]
    fn several_computers_make_one_list() {
        let v = |id: &str, moved| Row { moved, ..row(id, "running") };
        let (here, there) = (agents(&[v("a", 5), v("b", 1)]), all_agents(&[v("a", 3)], "box", "Box"));
        let all = together(here.iter().chain(&there));
        assert_eq!(all.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), ["t3code://threads/e/a", "t3code://threads/box/a", "t3code://threads/e/b"]);
        assert_eq!((all[1].place.as_str(), all[1].moved), ("Box", 0));
    }
    #[test]
    fn what_was_held_back() {
        let asks = |id: &str| Row { request: "command".into(), ..row(id, "running") };
        let held = agents(&[row("a", "completed"), row("b", "completed"), asks("c"), asks("d"), row("e", "failed")]);
        // By now `b` works again and `d` has its answer.
        let now = agents(&[row("a", "completed"), row("b", "running"), asks("c"), row("d", "running"), row("e", "failed"), row("f", "completed")]);
        assert_eq!(still(&held, &now).iter().map(|a| a.title.as_str()).collect::<String>(), "cea");
    }
    #[test]
    fn where_a_link_may_lead() {
        for (s, to) in [
            ("t3code://threads/e/t", Some("t3code://threads/e/t")),
            ("t3-thread://v2/e/t", Some("t3code://threads/e/t")),
            ("abc-1", Some("t3code://threads/own/abc-1")),
            (" https://x.example/a?b=1 ", Some("https://x.example/a?b=1")),
            ("https://", None),
            ("http://x.example", None),
            ("file:///c:/x.exe", None),
            ("ms-settings:about", None),
            ("t3code://pair/e", None),
            ("t3code://threads/e", None),
            ("t3code://threads/e/t/../x", None),
            ("C:\\x.exe", None),
            ("a b", None),
            ("", None),
        ] {
            assert_eq!(target(s, "own").as_deref(), to, "{s}");
        }
        assert_eq!(target("abc", ""), None);
    }
    #[test]
    fn only_changes_are_news() {
        let v = |s: &str, run: &str| agents(&[Row { run: run.into(), ..row("a", s) }]);
        let phases = |was: &[Agent], now: &[Agent]| news(was, now).iter().map(|a| a.phase).collect::<Vec<_>>();
        assert_eq!(phases(&v("running", "1"), &v("completed", "1")), [Phase::Done]);
        assert_eq!(phases(&v("completed", "1"), &v("completed", "2")), [Phase::Done], "it was over before the next look");
        assert_eq!(phases(&v("completed", "1"), &v("completed", "1")), []);
        assert_eq!(phases(&[], &v("completed", "1")), []);
        assert_eq!(phases(&v("running", "1"), &v("interrupted", "1")), []);
        let asks = agents(&[Row { request: "user_input".into(), ..row("a", "running") }]);
        assert_eq!(phases(&v("running", "1"), &asks), [Phase::Question]);
        assert_eq!(phases(&asks, &asks), []);
        assert!(!Phase::Done.wanted(Agents::Needed) && Phase::Done.wanted(Agents::All) && !Phase::Question.wanted(Agents::Off));
    }
}
