//! Machines rented from boxd.sh, as its own program `boxd` tells of them.
use crate::machines::plain;
use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Running,
    /// Asleep, and back at once: its memory is kept.
    Standby,
    /// Asleep, with its memory on the disk, where it costs less.
    Hibernated,
    /// Off. Only starting it brings it back.
    Stopped,
    /// On its way from one to another, or something new.
    Other(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Cloud {
    /// What `boxd` is told: the name with the region, which it always understands.
    pub id: String,
    /// What it is called here. The region is only of interest where there are several.
    pub name: String,
    pub state: State,
    /// Such as `2x8G`: processors and memory.
    pub size: String,
    /// Its website.
    pub url: Option<String>,
    /// Others in the organization work on it too.
    pub shared: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Boxd {
    /// `boxd` is not on this computer.
    Missing,
    SignedOut,
    /// Why there is no list, in the words of `boxd`, or nothing.
    Silent(String),
    Machines(Vec<Cloud>),
}

/// The answer of `boxd machine list --json`, running ones first.
pub fn list(json: &str) -> Option<Vec<Cloud>> {
    let v: Value = serde_json::from_str(json).ok()?;
    let text = |v: &Value| v.as_str().unwrap_or_default().trim().to_string();
    let one = |m: &Value| {
        let (name, region) = (text(&m["name"]), text(&m["region"]));
        let id = if region.is_empty() { name.clone() } else { format!("{name}.{region}") };
        // It ends up on a command line.
        plain(&id).then(|| Cloud {
            state: match text(&m["status"]).to_lowercase().as_str() {
                "running" => State::Running,
                "standby" | "suspended" => State::Standby,
                "hibernated" => State::Hibernated,
                "stopped" => State::Stopped,
                _ => State::Other(text(&m["status"])),
            },
            size: text(&m["size"]),
            url: Some(text(&m["url"])).and_then(|u| site(&u)),
            shared: text(&m["sharing"]) == "shared",
            id,
            name,
        })
    };
    let mut out: Vec<Cloud> = v.as_array()?.iter().filter_map(one).collect();
    let place = |m: &Cloud| m.id[m.name.len()..].to_string();
    if out.iter().any(|m| place(m) != place(&out[0])) {
        out.iter_mut().for_each(|m| m.name = m.id.clone());
    }
    out.sort_by_key(|m| (m.state != State::Running, m.state == State::Stopped, m.id.to_lowercase()));
    Some(out)
}
/// An address that is safe to open: only a website, and nothing but its name and path.
fn site(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://").unwrap_or(url);
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    (plain(host) && path.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-/".contains(&b))).then(|| format!("https://{rest}"))
}
/// The name of the machine that `boxd machine new --json` has made.
pub fn made(json: &str) -> Option<String> {
    let v: Value = serde_json::from_str(json).ok()?;
    v["name"].as_str().filter(|n| plain(n)).map(Into::into)
}

/// What `boxd` says when it does not do something. `None`: somebody has to sign in first.
pub fn reason(said: &str) -> Option<String> {
    let low = said.to_lowercase();
    if ["auth login", "logged in", "login expired", "invalid or expired"].iter().any(|s| low.contains(s)) {
        return None;
    }
    let line = said.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or_default();
    Some(line.strip_prefix("error:").or(line.strip_prefix("Error:")).unwrap_or(line).trim().chars().take(160).collect())
}

/// A name `boxd` may take for a new machine, from what somebody typed.
pub fn new_name(typed: &str) -> Option<String> {
    let t = typed.trim().to_lowercase();
    let fits = t.len() < 64 && t.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') && !t.starts_with('-') && !t.ends_with('-');
    (fits && !t.is_empty()).then_some(t)
}

/// For PowerShell, without double quotes, see `machines::script`. The shell there hands on how its last command ended, so
/// only one that is over at once has a reason that must stay on the screen.
pub fn script(program: &str, args: &[&str]) -> Option<String> {
    let program = program.replace('\'', "''");
    (!program.contains('"') && args.iter().all(|a| plain(a)))
        .then(|| format!("$t = Get-Date; & '{program}' {}; if ($LASTEXITCODE -ne 0 -and ((Get-Date) - $t).TotalSeconds -lt 15) {{ pause }}", args.join(" ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_is_read() {
        let l = list(
            r#"[{"name":"old","status":"stopped","size":"1x4G","url":"","sharing":"private"},{"name":"nap","status":"suspended","url":"https://nap.boxd.sh"},
            {"name":"web","status":"running","size":"2x8G","url":"https://web.boxd.sh","sharing":"shared","region":"nyc","new":[1]},{"name":"deep","status":"hibernated"},{"name":"egg","status":"starting"},
            {"name":"$(calc)","status":"running"},{"name":"-y","status":"running"},{"status":"running"},7]"#,
        )
        .unwrap();
        assert_eq!(l.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["web.nyc", "deep", "egg", "nap", "old"]);
        assert_eq!(l[0], Cloud { id: "web.nyc".into(), name: "web.nyc".into(), state: State::Running, size: "2x8G".into(), url: Some("https://web.boxd.sh".into()), shared: true });
        assert_eq!((&l[1].state, &l[2].state, &l[3].state, &l[4].url), (&State::Hibernated, &State::Other("starting".into()), &State::Standby, &None));
        let one = list(r#"[{"name":"web","region":"fra","status":"hibernated","url":"web.boxd.sh"},{"name":"db","region":"fra","status":"hibernated"}]"#).unwrap();
        assert_eq!(one.iter().map(|m| (m.name.as_str(), m.id.as_str())).collect::<Vec<_>>(), [("db", "db.fra"), ("web", "web.fra")]);
        assert_eq!((list("[]"), list("{}"), list("Opening your browser")), (Some(vec![]), None, None));
    }
    #[test]
    fn only_websites_are_opened() {
        assert_eq!(site("web.boxd.sh").as_deref(), Some("https://web.boxd.sh"));
        assert_eq!(site("https://web.boxd.sh/a-b").as_deref(), Some("https://web.boxd.sh/a-b"));
        for bad in ["", "file:///c:/x", "http://x", "https://a b", "https://x/\" calc", "https://a@b", "calc.exe:x"] {
            assert_eq!(site(bad), None, "{bad}");
        }
    }
    #[test]
    fn a_missing_login_is_not_an_error() {
        assert_eq!(reason("not logged in. Run `boxd login` to authenticate, or pass --token"), None);
        assert_eq!(reason("Error: token is invalid or expired\n\nSign in again:\n  boxd auth login"), None);
        assert_eq!(reason("\nerror: machine limit reached\nask for more").as_deref(), Some("machine limit reached"));
        assert_eq!(reason("").as_deref(), Some(""));
    }
    #[test]
    fn nothing_slips_into_the_command() {
        assert_eq!(["Web-1 ", "", "-x", "a b", "a;b", "x-", "web.nyc"].map(new_name), [Some("web-1".into()), None, None, None, None, None, None]);
        assert_eq!((made(r#"{"name":"swift-fox","url":"x"}"#).as_deref(), made(r#"{"name":"a b"}"#), made("")), (Some("swift-fox"), None, None));
        assert!(script(r"C:\Bob's\boxd.exe", &["connect", "web.nyc"]).unwrap().contains(r"& 'C:\Bob''s\boxd.exe' connect web.nyc;"));
        assert_eq!(script("boxd", &["connect", "a;b"]), None);
    }
}
