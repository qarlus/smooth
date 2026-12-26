//! Who signs in to which computer: `servers.toml`, which Smooth fills in from the `ssh` commands somebody has typed, and which they may change.
use crate::machines::{plain, Host, Peer, Ssh, Status};
use serde::Deserialize;

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Login {
    /// The computer: its name in the network, its address, or its name for `ssh`.
    pub name: String,
    pub user: String,
    /// How `ssh` reaches it, when not by its name. `ssh` may know its key only by this one.
    pub address: String,
    /// A key other than those `ssh` tries anyway.
    pub key: String,
    pub port: Option<u16>,
}
/// The file, as far as it can be read.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Book {
    pub logins: Vec<Login>,
    /// Somebody made a mistake in it. It is left alone until that is put right.
    pub broken: bool,
}

pub const HEAD: &str = "# Who signs in to which server. Smooth adds servers it finds in the ssh commands you have typed.
# It never changes or removes what is here, so you can: name and user are enough, the rest is optional.
#
# [[server]]
# name = \"web\"
# user = \"ada\"
# address = \"203.0.113.7\"
# key = \"~/.ssh/id_ed25519\"
# port = 22
";

pub fn read(text: &str) -> Book {
    #[derive(Deserialize)]
    struct File {
        #[serde(default)]
        server: Vec<Login>,
    }
    match toml::from_str::<File>(text) {
        Ok(f) => Book { logins: f.server, broken: false },
        Err(_) => Book { logins: vec![], broken: true },
    }
}
/// How one more is written at the end of the file.
pub fn entry(l: &Login) -> String {
    let text = |s: &str| toml::Value::String(s.into()).to_string();
    let mut out = format!("\n[[server]]\nname = {}\nuser = {}\n", text(&l.name), text(&l.user));
    for (k, v) in [("address", &l.address), ("key", &l.key)] {
        if !v.is_empty() {
            out += &format!("{k} = {}\n", text(v));
        }
    }
    out + &l.port.map_or(String::new(), |p| format!("port = {p}\n"))
}

/// The `ssh` commands among everything typed into a terminal, oldest first. Nothing else of it is looked at.
pub fn typed(history: &str) -> Vec<Login> {
    history.lines().filter_map(command).collect()
}
fn command(line: &str) -> Option<Login> {
    let line = line.trim();
    let rest = line.strip_prefix("ssh.exe").or(line.strip_prefix("ssh"))?;
    rest.starts_with(char::is_whitespace).then_some(())?;
    let mut l = Login::default();
    let mut words = words(rest).into_iter();
    while let Some(w) = words.next() {
        let Some(option) = w.strip_prefix('-') else {
            // The computer. What follows is for it to run.
            let (user, host) = w.rsplit_once('@').map_or((None, w.as_str()), |(u, h)| (Some(u), h));
            l.name = host.into();
            if let Some(u) = user {
                l.user = u.into();
            }
            return (plain(&l.name) && plain(&l.user)).then_some(l);
        };
        // Several can be in one word, the last of them with its value: `-Nti key`.
        if let Some(i) = option.find(|c| "BbcDEeFIiJLlmOoPpQRSWw".contains(c)) {
            let (what, glued) = (option.as_bytes()[i], &option[i + 1..]);
            let value = if glued.is_empty() { words.next()? } else { glued.to_string() };
            match what {
                b'i' => l.key = home(&value),
                b'l' => l.user = value,
                b'p' => l.port = value.parse().ok().filter(|p| *p != 22),
                _ => {}
            }
        }
    }
    None
}
fn words(s: &str) -> Vec<String> {
    let (mut out, mut now, mut quote) = (vec![], None::<String>, None);
    for c in s.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                now.get_or_insert_default();
            }
            None if c.is_whitespace() => out.extend(now.take()),
            None if matches!(c, '|' | ';' | '&' | '>') => break,
            _ => now.get_or_insert_default().push(c),
        }
    }
    out.extend(now);
    out
}
/// The ways to write one's own folder, as `~`.
fn home(path: &str) -> String {
    let path = path.replace('\\', "/");
    let low = path.to_lowercase();
    let own = ["$env:userprofile/", "%userprofile%/", "$home/"].into_iter().find(|p| low.starts_with(p));
    own.map_or(path.clone(), |p| format!("~/{}", &path[p.len()..]))
}

/// All a computer goes by.
pub fn names<'a>(peer: Option<&'a Peer>, host: Option<&'a Host>) -> Vec<&'a str> {
    let peer = peer.into_iter().flat_map(|p| [p.name.as_str(), &p.full, &p.ip]);
    peer.chain(host.into_iter().flat_map(|h| [h.alias.as_str(), &h.name])).filter(|n| !n.is_empty()).collect()
}
pub fn find<'a>(book: &'a [Login], names: &[&str]) -> Option<&'a Login> {
    book.iter().find(|l| names.iter().any(|n| l.name.eq_ignore_ascii_case(n) || l.address.eq_ignore_ascii_case(n)))
}
/// The computers of the list that the file says nothing about, and `ssh` does not know who signs in there either.
pub fn missing(status: &Status, ssh: &Ssh, book: &Book) -> Vec<Vec<String>> {
    let host = |p: &Peer| ssh.hosts.iter().find(|h| names(Some(p), None).iter().any(|n| h.alias.eq_ignore_ascii_case(n) || h.name.eq_ignore_ascii_case(n)));
    let peers = status.peers.iter().map(|p| (Some(p), host(p)));
    let alone = ssh.hosts.iter().filter(|h| !status.peers.iter().any(|p| host(p).is_some_and(|x| x.alias == h.alias))).map(|h| (None, Some(h)));
    let open = peers.chain(alone).filter(|(_, h)| h.is_none_or(|h| h.user.is_none())).map(|(p, h)| names(p, h));
    open.filter(|n| find(&book.logins, n).is_none()).map(|n| n.into_iter().map(Into::into).collect()).collect()
}
/// Who signs in to those computers of the network that `ssh` knows.
pub fn known<'a>(status: &Status, ssh: &'a Ssh) -> Vec<&'a str> {
    let there = |h: &&Host| status.peers.iter().any(|p| names(Some(p), None).iter().any(|n| h.alias.eq_ignore_ascii_case(n) || h.name.eq_ignore_ascii_case(n)));
    ssh.hosts.iter().filter(there).filter_map(|h| h.user.as_deref()).collect()
}
/// What was typed about these computers. Somebody may have tried several names on one: it is the one used most, and then the one that is used more
/// on the others, where `known` are those that `ssh` has been told of.
pub fn learn(missing: &[Vec<String>], typed: &[Login], known: &[&str]) -> Vec<Login> {
    let about: Vec<Vec<&Login>> = missing.iter().map(|names| typed.iter().filter(|t| names.iter().any(|n| n.eq_ignore_ascii_case(&t.name))).collect()).collect();
    let on = |user: &str| about.iter().filter(|a| a.iter().any(|t| t.user == user)).count() + known.iter().filter(|k| **k == user).count();
    let ever = |user: &str| about.iter().flatten().filter(|t| t.user == user).count();
    let one = |(names, about): (&Vec<String>, &Vec<&Login>)| {
        let often = |user: &str| about.iter().filter(|t| t.user == user).count();
        // The last of equals wins, which is the one typed last.
        let best = about.iter().max_by_key(|t| (often(&t.user), on(&t.user), ever(&t.user)))?;
        let own = || about.iter().rev().filter(|t| t.user == best.user);
        let address = own().next()?.name.clone();
        Some(Login {
            name: names[0].clone(),
            user: best.user.clone(),
            address: if address.eq_ignore_ascii_case(&names[0]) { String::new() } else { address },
            key: own().find(|t| !t.key.is_empty()).map_or(String::new(), |t| t.key.clone()),
            port: own().next()?.port,
        })
    };
    missing.iter().zip(&about).filter_map(one).collect()
}
/// Who most likely signs in where nobody has said so.
pub fn usual(book: &Book) -> Option<&str> {
    let users = || book.logins.iter().map(|l| l.user.as_str()).filter(|u| plain(u));
    users().rev().max_by_key(|u| users().filter(|x| x == u).count())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::machines::ssh;

    fn peer(name: &str, ip: &str) -> Peer {
        Peer { name: name.into(), full: format!("{name}.tail1.ts.net"), ip: ip.into(), shell: true, online: true, ..Default::default() }
    }
    fn login(name: &str, user: &str, address: &str) -> Login {
        Login { name: name.into(), user: user.into(), address: address.into(), ..Default::default() }
    }

    #[test]
    fn only_ssh_commands_are_read() {
        let t = typed("git push\nset TOKEN=ada@secret\nssh web\nssh -N -L 9:127.0.0.1:9 ada@web\nssh -o IdentitiesOnly=yes -i \"$env:USERPROFILE\\.ssh\\a key\" -p 2222 ada@10.0.0.1 'ls | x'\nssh -vvv -l root web; rm x\nssh-keygen -C bob@home\nssh -i\nssh a@b@c d\nssh x@$(calc)\nssh.exe -tp2022 bob@db");
        assert_eq!(t.iter().map(|l| (l.name.as_str(), l.user.as_str())).collect::<Vec<_>>(), [("web", "ada"), ("10.0.0.1", "ada"), ("web", "root"), ("db", "bob")]);
        assert_eq!((t[1].key.as_str(), t[1].port, t[3].port), ("~/.ssh/a key", Some(2222), Some(2022)));
    }
    #[test]
    fn the_usual_name_wins_over_a_single_try() {
        let s = Status { peers: vec![peer("one", "100.1.1.1"), peer("two", "100.1.1.2"), peer("three", "100.1.1.3"), peer("four", "100.1.1.4")], ..Default::default() };
        let c = ssh("Host four\n User ada");
        let open = missing(&s, &c, &Book::default());
        assert_eq!(open.iter().map(|n| n[0].as_str()).collect::<Vec<_>>(), ["one", "two", "three"]);
        let t = typed("ssh ada@100.1.1.1\nssh -i ~/.ssh/k ada@100.1.1.1\nssh ada@100.1.1.1\nssh root@100.1.1.1\nssh root@two\nssh ada@TWO\nssh root@two\nssh ada@two\nssh root@two\nssh ada@two\nssh root@nowhere\nssh root@nowhere");
        let l = learn(&open, &t, &known(&s, &c));
        assert_eq!(l, [Login { key: "~/.ssh/k".into(), ..login("one", "ada", "100.1.1.1") }, login("two", "ada", "")]);
        // A tie goes to who is known elsewhere, whoever was typed last.
        let tie = typed("ssh ada@one\nssh ada@two\nssh root@two");
        assert_eq!(learn(&open, &tie, &[])[1].user, "ada");
        // One server is only known to `ssh`, on the other both were tried once.
        let tie = typed("ssh ada@one\nssh root@one");
        assert_eq!(learn(&open, &tie, &known(&s, &c))[0].user, "ada");
        assert_eq!(learn(&open, &tie, &[])[0].user, "root");
    }
    #[test]
    fn the_file_is_only_added_to() {
        let l = Login { key: "C:/a \"b\"/k".into(), port: Some(2222), ..login("web", "ada", "10.0.0.1") };
        let text = format!("{HEAD}{}{}", entry(&l), entry(&login("db", "root", "")));
        assert_eq!(read(&text), Book { logins: vec![l, login("db", "root", "")], broken: false });
        assert_eq!((read(HEAD), read("")), (Book::default(), Book::default()));
        assert!(read("[[server]]\nname = web").broken);
        let s = Status { peers: vec![peer("web", "10.0.0.1")], ..Default::default() };
        assert!(missing(&s, &Ssh::default(), &read(&text)).is_empty());
    }
    #[test]
    fn a_guess_needs_somebody() {
        assert_eq!(usual(&Book::default()), None);
        let b = Book { logins: vec![login("a", "root", ""), login("b", "ada", ""), login("c", "ada", ""), login("d", "", "")], broken: false };
        assert_eq!(usual(&b), Some("ada"));
    }
}
