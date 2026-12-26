//! Computers one can work on from here: those of the user's Tailscale network, and those named in the settings of `ssh`.
use crate::date::Date;
use crate::logins::{self as book, Book, Login};
use serde_json::Value;

/// How the network of Tailscale is doing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Net {
    /// Not on this computer.
    #[default]
    Missing,
    Off,
    /// Its service does not answer, or is only just starting.
    Waiting,
    /// Somebody has to sign in first.
    SignedOut,
    On,
}

/// What Tailscale knows of another computer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Peer {
    /// The short name it goes by in the network.
    pub name: String,
    /// The same with the name of the network, in lower case.
    pub full: String,
    pub ip: String,
    pub online: bool,
    /// When it was last there, in UTC.
    pub seen: Option<i64>,
    /// While something is being sent: straight there, or through a relay, which is slower.
    pub direct: Option<bool>,
    /// Most likely lets one in: phones and the like do not.
    pub shell: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub net: Net,
    pub peers: Vec<Peer>,
    /// Short names can be used, not only addresses.
    pub names: bool,
    /// What Tailscale complains about.
    pub complaint: Option<String>,
}

/// The answer of `tailscale status --json`.
pub fn status(json: &str) -> Option<Status> {
    let v: Value = serde_json::from_str(json).ok()?;
    let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
    let net = match v["BackendState"].as_str()? {
        "Running" => Net::On,
        "Stopped" => Net::Off,
        "NeedsLogin" | "NeedsMachineAuth" => Net::SignedOut,
        _ => Net::Waiting,
    };
    let peer = |p: &Value| {
        let full = text(&p["DNSName"]).trim_end_matches('.').to_lowercase();
        let name = full.split('.').next().unwrap_or_default().to_string();
        // Those that only pass traffic on belong to somebody else.
        if name.is_empty() || full.ends_with(".mullvad.ts.net") || p["ShareeNode"] == true {
            return None;
        }
        let online = p["Online"] == true;
        let os = text(&p["OS"]).to_lowercase();
        Some(Peer {
            shell: matches!(os.as_str(), "linux" | "freebsd" | "openbsd") || p["sshHostKeys"].as_array().is_some_and(|k| !k.is_empty()),
            ip: p["TailscaleIPs"].as_array().and_then(|a| a.first()).map(text).unwrap_or_default(),
            seen: p["LastSeen"].as_str().and_then(moment).filter(|_| !online),
            direct: (online && p["Active"] == true).then(|| !text(&p["CurAddr"]).is_empty()),
            name,
            full,
            online,
        })
    };
    Some(Status {
        net,
        // Without the network nobody can say who is there.
        peers: v["Peer"].as_object().into_iter().flatten().filter_map(|(_, p)| peer(p)).filter(|_| net == Net::On).collect(),
        names: v["CurrentTailnet"]["MagicDNSEnabled"] == true,
        complaint: v["Health"].as_array().and_then(|h| h.first()).map(text).filter(|h| !h.is_empty() && net == Net::On),
    })
}
/// `2026-12-19T00:48:12.1Z` in seconds. The year 1 stands for never.
fn moment(s: &str) -> Option<i64> {
    let day = Date::parse(s.get(..10)?)?;
    let n = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    (day.y > 1970 && s.ends_with('Z')).then_some(())?;
    Some(day.at(n(11..13)? * 60 + n(14..16)?) + n(17..19)?)
}

/// A computer the settings of `ssh` have a name for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Host {
    pub alias: String,
    /// Its real name or address.
    pub name: String,
    pub user: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ssh {
    pub hosts: Vec<Host>,
    /// Who signs in where nothing else is said.
    pub user: Option<String>,
}

/// Reads `~/.ssh/config`. Only what is needed to show a list: `ssh` itself reads the rest.
pub fn ssh(config: &str) -> Ssh {
    let mut out = Ssh::default();
    // Which hosts the lines are about, and whether they are about all of them.
    let (mut now, mut all) = (0..0, true);
    for line in config.lines() {
        let line = line.trim();
        let Some((key, value)) = line.split_once(|c: char| c.is_whitespace() || c == '=') else { continue };
        let value = value.trim_start_matches(|c: char| c.is_whitespace() || c == '=').trim();
        let one = value.trim_matches('"');
        match key.to_lowercase().as_str() {
            "host" => {
                let from = out.hosts.len();
                let names = value.split_whitespace().map(|n| n.trim_matches('"'));
                out.hosts.extend(names.filter(|n| plain(n)).map(|n| Host { alias: n.into(), name: n.into(), user: None }));
                (now, all) = (from..out.hosts.len(), value == "*");
            }
            "match" => (now, all) = (0..0, false),
            "hostname" => out.hosts[now.clone()].iter_mut().for_each(|h| h.name = one.replace("%h", &h.alias)),
            // The first word on something is the one that counts.
            "user" if all => out.user = out.user.take().or(Some(one.into())),
            "user" => out.hosts[now.clone()].iter_mut().for_each(|h| h.user = h.user.take().or(Some(one.into()))),
            _ => {}
        }
    }
    out
}

/// Fit to be handed to `ssh`: nothing it would take for an option, and nothing a command line would.
pub fn plain(s: &str) -> bool {
    !s.is_empty() && !s.starts_with(['-', '.']) && s.len() < 254 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}
/// `karl@web`, or only `web`, as somebody types it.
pub fn target(s: &str) -> Option<String> {
    let (user, host) = s.trim().split_once('@').map_or((None, s.trim()), |(u, h)| (Some(u), h));
    (plain(host) && user.is_none_or(plain)).then(|| s.trim().to_string())
}
/// `karl, root@web`: who signs in, and who does in one place.
pub fn logins(s: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for l in s.split([',', ';', ' ']).filter_map(target) {
        if !out.contains(&l) {
            out.push(l);
        }
    }
    out
}

/// A line of the list.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Machine {
    pub name: String,
    /// To be copied.
    pub address: String,
    /// The full name in the network.
    pub full: String,
    /// `None`: only `ssh` knows it, and nobody has asked.
    pub online: Option<bool>,
    pub seen: Option<i64>,
    pub direct: Option<bool>,
    /// What `ssh` is told. `None` as long as nobody knows who signs in there.
    pub target: Option<String>,
    /// A key and a port, where `ssh` would not find them itself.
    pub key: String,
    pub port: Option<u16>,
}
impl Machine {
    /// There is a point in trying.
    pub fn open(&self) -> bool {
        self.online != Some(false)
    }
    /// Who signs in, as far as it is said here and not in the settings of `ssh`.
    pub fn user(&self) -> Option<&str> {
        self.target.as_ref()?.split_once('@').map(|t| t.0)
    }
}

/// Places for code, which have no shell.
fn code(h: &Host) -> bool {
    h.user.as_deref() == Some("git") || ["github.com", "gitlab.com", "bitbucket.org", "ssh.dev.azure.com"].contains(&h.name.to_lowercase().as_str())
}
/// All of them, those that are there first.
pub fn list(status: &Status, ssh: &Ssh, logins: &[String], book: &Book) -> Vec<Machine> {
    let own = |names: &[&str]| logins.iter().filter_map(|l| l.split_once('@')).find(|(_, h)| names.iter().any(|n| h.eq_ignore_ascii_case(n))).map(|l| l.0);
    let anywhere = logins.iter().find(|l| !l.contains('@')).map(String::as_str);
    let known = |names: &[&str]| book::find(&book.logins, names).filter(|l| plain(&l.user));
    let told = |l: &Login, place: &str| format!("{}@{}", l.user, if l.address.is_empty() { place } else { &l.address });
    let guess = book::usual(book);
    let whom = |user: Option<&str>, host: &str| user.map(|u| format!("{u}@{host}"));
    let mut taken = vec![];
    let mut out = vec![];
    for p in &status.peers {
        let names = [p.name.as_str(), &p.full, &p.ip];
        let host = ssh.hosts.iter().position(|h| [&h.alias, &h.name].iter().any(|x| names.iter().any(|n| x.eq_ignore_ascii_case(n))));
        let special = own(&names).or_else(|| own(&[&ssh.hosts.get(host?)?.alias]));
        taken.extend(host);
        let known = known(&book::names(Some(p), host.map(|i| &ssh.hosts[i]))).filter(|_| special.is_none());
        if !p.shell && host.is_none() && special.is_none() && known.is_none() {
            continue;
        }
        let place = if status.names { &p.name } else { &p.ip };
        let target = match host.map(|i| &ssh.hosts[i]) {
            h if known.is_some() => known.map(|l| told(l, h.map_or(place, |h| &h.alias))),
            // `ssh` knows the way, and maybe the key.
            Some(h) if special.is_none() && (h.user.is_some() || anywhere.is_none() && ssh.user.is_some()) => Some(h.alias.clone()),
            Some(h) => whom(special.or(anywhere).or(guess), &h.alias),
            None => whom(special.or(anywhere), place).or_else(|| ssh.user.as_ref().map(|_| place.clone())).or_else(|| whom(guess, place)),
        };
        out.push(Machine {
            name: p.name.clone(),
            address: p.ip.clone(),
            full: p.full.clone(),
            online: Some(p.online),
            seen: p.seen,
            direct: p.direct,
            target: target.filter(|t| self::target(t).is_some()),
            key: known.map_or(String::new(), |l| l.key.clone()),
            port: known.and_then(|l| l.port),
        });
    }
    for (i, h) in ssh.hosts.iter().enumerate() {
        if taken.contains(&i) || code(h) || out.iter().any(|m| m.name.eq_ignore_ascii_case(&h.alias)) {
            continue;
        }
        let special = own(&[&h.alias, &h.name]);
        let known = known(&book::names(None, Some(h))).filter(|_| special.is_none());
        let target = if let Some(l) = known {
            Some(told(l, &h.alias)).filter(|t| self::target(t).is_some())
        } else if special.is_none() && (h.user.is_some() || ssh.user.is_some()) {
            Some(h.alias.clone())
        } else {
            whom(special.or(anywhere), &h.alias)
        };
        let (key, port) = known.map_or(Default::default(), |l| (l.key.clone(), l.port));
        out.push(Machine { name: h.alias.clone(), address: h.name.clone(), target, key, port, ..Default::default() });
    }
    out.sort_by_key(|m| (m.online == Some(false), m.online.is_none(), m.name.to_lowercase()));
    out
}

/// How new an `ssh` is, from what `ssh -V` says. Servers with today's rules turn old ones away.
pub fn version(said: &str) -> (u32, u32) {
    let rest = said.trim().strip_prefix("OpenSSH_").unwrap_or_default();
    let mut n = rest.trim_start_matches("for_Windows_").split(|c: char| !c.is_ascii_digit()).map(|n| n.parse().unwrap_or(0));
    (n.next().unwrap_or(0), n.next().unwrap_or(0))
}
/// For PowerShell: sign in, and when that did not work, leave the reason on the screen.
/// There is no double quote in it, so it gets through any number of command lines unharmed.
/// `agent` is where an agent for keys listens. `ssh` gives it what the user unlocks.
pub fn script(program: &str, target: &str, key: &str, port: Option<u16>, agent: Option<&str>) -> Option<String> {
    let target = self::target(target)?;
    let quoted = |s: &str| (!s.contains(['"', '\n', '\r'])).then(|| format!("'{}'", s.replace('\'', "''")));
    let key = if key.is_empty() { String::new() } else { format!("-i {} ", quoted(key)?) };
    let port = port.map_or(String::new(), |p| format!("-p {p} "));
    let (first, agent) = match agent {
        Some(a) => (format!("$env:SSH_AUTH_SOCK = {}; ", quoted(a)?), "-o AddKeysToAgent=yes "),
        None => (String::new(), ""),
    };
    Some(format!("{first}& {} {agent}{key}{port}{target}; if ($LASTEXITCODE -eq 255) {{ pause }}", quoted(program)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANSWER: &str = r#"{"BackendState":"Running","Health":[],"CurrentTailnet":{"MagicDNSEnabled":true},"Peer":{
        "a":{"HostName":"Studio","DNSName":"studio.tail1.ts.net.","OS":"linux","TailscaleIPs":["100.1.1.1","fd7a::1"],"Online":true,"Active":true,"CurAddr":"1.2.3.4:41641","LastSeen":"0001-01-01T00:00:00Z"},
        "b":{"HostName":"Attic","DNSName":"attic.tail1.ts.net.","OS":"linux","TailscaleIPs":["100.1.1.2"],"Online":false,"Active":false,"CurAddr":"","LastSeen":"2026-12-19T00:48:12.1Z"},
        "c":{"HostName":"Phone","DNSName":"phone.tail1.ts.net.","OS":"android","TailscaleIPs":["100.1.1.3"],"Online":true},
        "d":{"HostName":"laptop","DNSName":"laptop.tail1.ts.net.","OS":"macOS","TailscaleIPs":["100.1.1.4"],"Online":true,"Active":true,"CurAddr":""},
        "e":{"HostName":"se-1","DNSName":"se-1.mullvad.ts.net.","OS":"linux","TailscaleIPs":["100.1.1.5"],"Online":true}}}"#;

    fn own(l: &str) -> Vec<String> {
        logins(l)
    }
    fn targets(s: &Status, c: &str, l: &str) -> Vec<(String, Option<String>)> {
        list(s, &ssh(c), &own(l), &Book::default()).into_iter().map(|m| (m.name, m.target)).collect()
    }

    #[test]
    fn only_computers_with_a_shell_are_listed() {
        let s = status(ANSWER).unwrap();
        assert_eq!((s.net, s.names, s.peers.len()), (Net::On, true, 4));
        let all = list(&s, &Ssh::default(), &own("karl"), &Book::default());
        assert_eq!(all.iter().map(|m| (m.name.as_str(), m.online, m.direct)).collect::<Vec<_>>(), [("studio", Some(true), Some(true)), ("attic", Some(false), None)]);
        assert_eq!((all[0].seen, all[1].seen), (None, Some(Date::new(2026, 12, 19).at(48) + 12)));
        assert_eq!(all[0].target.as_deref(), Some("karl@studio"));
        // A Mac is there as soon as somebody says who signs in to it.
        let all = list(&s, &Ssh::default(), &own("karl, ada@laptop"), &Book::default());
        assert_eq!((all[0].name.as_str(), all[0].target.as_deref(), all[0].direct), ("laptop", Some("ada@laptop"), Some(false)));
    }
    #[test]
    fn nobody_is_there_without_the_network() {
        let off = |state: &str| status(&ANSWER.replace("Running", state)).unwrap();
        assert_eq!(["Stopped", "NeedsLogin", "Starting", "NoState"].map(|s| off(s).net), [Net::Off, Net::SignedOut, Net::Waiting, Net::Waiting]);
        assert!(off("Stopped").peers.is_empty());
        assert_eq!((status(""), status("{}"), status("[1]")), (None, None, None));
        // Hosts of `ssh` stay: they may be anywhere.
        assert_eq!(targets(&off("Stopped"), "Host web\n User ada", ""), [("web".into(), Some("web".into()))]);
        let ill = status(&ANSWER.replace(r#""Health":[]"#, r#""Health":["DNS is unwell"]"#)).unwrap();
        assert_eq!(ill.complaint.as_deref(), Some("DNS is unwell"));
    }
    #[test]
    fn whoever_is_named_most_exactly_signs_in() {
        let s = status(ANSWER).unwrap();
        let studio = |c: &str, l: &str| targets(&s, c, l).into_iter().find(|t| t.0 == "studio").unwrap().1;
        assert_eq!(studio("", ""), None);
        assert_eq!(studio("", "karl root@studio").as_deref(), Some("root@studio"));
        // By its address `ssh` calls it something else.
        let c = "Host box\n  HostName 100.1.1.1\n  User ada\n";
        assert_eq!(studio(c, "karl").as_deref(), Some("box"));
        assert_eq!(studio(c, "karl, root@STUDIO").as_deref(), Some("root@box"));
        assert_eq!(studio(c, "karl, root@box").as_deref(), Some("root@box"));
        assert_eq!(studio("Host box\n HostName studio", "karl").as_deref(), Some("karl@box"));
        assert_eq!(studio("Host *\n User ada", "").as_deref(), Some("studio"));
        assert_eq!(studio("Host *\n User ada", "karl").as_deref(), Some("karl@studio"));
        assert!(!targets(&s, c, "").iter().any(|t| t.0 == "box"), "it is not there twice");
        let nameless = Status { names: false, ..s.clone() };
        assert_eq!(list(&nameless, &Ssh::default(), &own("karl"), &Book::default())[0].target.as_deref(), Some("karl@100.1.1.1"));
    }
    #[test]
    fn settings_of_ssh_are_read_as_ssh_does() {
        let c =
            "User=all\nHost web  w2 *.lan !x\n\tHostName = \"10.0.0.%h\"\n\tUser ada\n User late\n# Host gone\nHost github.com\n User git\nMatch host web\n User other\nHost *\n User any\nHost old\n";
        let s = ssh(c);
        assert_eq!(s.user.as_deref(), Some("all"));
        assert_eq!(s.hosts.iter().map(|h| h.alias.as_str()).collect::<Vec<_>>(), ["web", "w2", "github.com", "old"]);
        assert_eq!((s.hosts[1].name.as_str(), s.hosts[1].user.as_deref()), ("10.0.0.w2", Some("ada")));
        assert_eq!(targets(&Status::default(), c, "").len(), 3, "GitHub has no shell");
        assert_eq!(ssh("Host\nHostName x\nUser"), Ssh::default());
    }
    #[test]
    fn nothing_slips_into_the_command() {
        for bad in ["", "-oProxyCommand=calc", "a b", "a;b", "a'b", "x@-y", "@web", "a@b@c", "$(x)", "a\nb", "a&b", "a\"b", ".."] {
            assert_eq!((target(bad), script("ssh", bad, "", None, None)), (None, None), "{bad}");
        }
        assert_eq!(logins("karl,, -x  root@web;karl"), ["karl", "root@web"]);
        assert_eq!(script(r"C:\Bob's\ssh.exe", "karl@web", "", None, None).unwrap(), r"& 'C:\Bob''s\ssh.exe' karl@web; if ($LASTEXITCODE -eq 255) { pause }");
        let odd = ANSWER.replace("studio.tail1", "$(calc).tail1");
        assert!(list(&status(&odd).unwrap(), &Ssh::default(), &own("karl"), &Book::default()).iter().filter(|m| m.name.contains('$')).all(|m| m.target.is_none()));
    }
    #[test]
    fn the_book_says_how_to_get_in() {
        let s = status(ANSWER).unwrap();
        let b = book::read("[[server]]\nname='studio'\nuser='ada'\naddress='100.1.1.1'\nkey='~/k'\nport=2222\n[[server]]\nname='LAPTOP'\nuser='eve'\n[[server]]\nname='attic'\nuser='$(x)'");
        let all = list(&s, &ssh("Host box\n HostName 100.1.1.1\n User ann"), &[], &b);
        let of = |n: &str| all.iter().find(|m| m.name == n).unwrap();
        assert_eq!((of("studio").target.as_deref(), of("studio").key.as_str(), of("studio").port), (Some("ada@100.1.1.1"), "~/k", Some(2222)));
        // A Mac is a server once somebody says who signs in. Nonsense counts as nothing, so the usual one is tried.
        assert_eq!((of("laptop").target.as_deref(), of("attic").user()), (Some("eve@laptop"), Some("ada")));
        assert_eq!(list(&s, &Ssh::default(), &own("karl root@studio"), &b)[1].target.as_deref(), Some("root@studio"));
        assert_eq!(script("ssh", "ada@web", "C:/Bob's/k", Some(2222), None).unwrap(), "& 'ssh' -i 'C:/Bob''s/k' -p 2222 ada@web; if ($LASTEXITCODE -eq 255) { pause }");
        assert_eq!(script("ssh", "ada@web", "k\" -oProxyCommand=calc", None, None), None);
        assert_eq!(
            script("ssh", "web", "", None, Some("C:/Bob's/a.sock")).unwrap(),
            "$env:SSH_AUTH_SOCK = 'C:/Bob''s/a.sock'; & 'ssh' -o AddKeysToAgent=yes web; if ($LASTEXITCODE -eq 255) { pause }"
        );
    }
    #[test]
    fn the_newest_ssh_is_found() {
        assert_eq!(["OpenSSH_for_Windows_9.5p2, LibreSSL 3.8.2", "OpenSSH_10.0p2, OpenSSL 3.2.4\n", "nonsense", ""].map(version), [(9, 5), (10, 0), (0, 0), (0, 0)]);
    }
}
