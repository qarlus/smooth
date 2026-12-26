//! Other computers: asks Tailscale who is there, and opens a terminal that signs in with `ssh`.
use smooth_core::clouds::{self, Boxd};
use smooth_core::logins::{self, Book, Login};
use smooth_core::machines::{self, Net, Ssh, Status};
use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

/// A file below the folder a variable names, if it is there.
fn under(var: &str, rest: &str) -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os(var)?).join(rest)).filter(|p| p.is_file())
}
/// Run something that says little, but do not wait for it forever. Whether it went well, what it said, and what it complained about.
fn ask(program: &PathBuf, args: &[&str], time: Duration) -> Option<(bool, String, String)> {
    run(Command::new(program).args(args), time)
}
fn run(c: &mut Command, time: Duration) -> Option<(bool, String, String)> {
    let mut c = c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).creation_flags(CREATE_NO_WINDOW.0).spawn().ok()?;
    type Heard = (Arc<Mutex<Vec<u8>>>, Option<std::thread::JoinHandle<()>>);
    fn all(from: Option<impl Read + Send + 'static>) -> Heard {
        let said = Arc::new(Mutex::new(vec![]));
        let to = said.clone();
        let reader = from.map(|mut f| {
            std::thread::spawn(move || {
                let mut b = [0; 8192];
                while let Ok(n @ 1..) = f.read(&mut b) {
                    to.lock().unwrap().extend_from_slice(&b[..n]);
                }
            })
        });
        (said, reader)
    }
    // Read while it runs: a full pipe would hold it up.
    let (out, err) = (all(c.stdout.take()), all(c.stderr.take()));
    let since = Instant::now();
    let ended = loop {
        match c.try_wait() {
            Ok(Some(s)) => break Some(s.success()),
            Ok(None) if since.elapsed() < time => std::thread::sleep(Duration::from_millis(5)),
            _ => {
                let _ = c.kill();
                let _ = c.wait();
                break None;
            }
        }
    };
    // Something it left running in the background may hold on to the pipe, so its end may never come.
    let over = Instant::now();
    let text = |(said, reader): Heard| {
        while reader.as_ref().is_some_and(|r| !r.is_finished()) && over.elapsed() < Duration::from_millis(500) {
            std::thread::sleep(Duration::from_millis(5));
        }
        let b = said.lock().unwrap();
        String::from_utf8_lossy(&b).into_owned()
    };
    Some((ended?, text(out), text(err)))
}

/// What there is to know, see `machines::list`.
pub type Seen = (Status, Ssh, Book);

/// `SMOOTH_TAILSCALE` names another program to ask, for trying things out.
fn tailscale() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("SMOOTH_TAILSCALE") {
        return Some(p.into());
    }
    under("ProgramFiles", r"Tailscale\tailscale.exe")
}
pub fn status() -> Status {
    let Some(exe) = tailscale() else { return Status::default() };
    let answer = ask(&exe, &["status", "--json"], Duration::from_secs(5)).and_then(|a| machines::status(&a.1));
    answer.unwrap_or(Status { net: Net::Waiting, ..Default::default() })
}
/// Connect with the network, or leave it. The error is what Tailscale says about it.
pub fn switch(on: bool) -> Result<(), String> {
    // Automatic checks leave the user's connection alone.
    if std::env::var_os("SMOOTH_TEST").is_some() && std::env::var_os("SMOOTH_TAILSCALE").is_none() {
        return Err("SMOOTH_TEST".into());
    }
    let exe = tailscale().unwrap_or_default();
    let args: &[&str] = if on { &["up", "--timeout=15s"] } else { &["down"] };
    match ask(&exe, args, Duration::from_secs(20)) {
        Some((true, ..)) => Ok(()),
        Some((_, _, why)) => Err(why.trim().lines().last().unwrap_or_default().into()),
        None => Err(String::new()),
    }
}
/// Its own window is where one signs in.
pub fn sign_in() {
    if let Some(p) = under("ProgramFiles", r"Tailscale\tailscale-ipn.exe") {
        crate::util::open(&p.to_string_lossy());
    }
}

pub fn ssh() -> Ssh {
    let file = under("USERPROFILE", r".ssh\config");
    file.and_then(|f| std::fs::read(f).ok()).map(|b| machines::ssh(&String::from_utf8_lossy(&b))).unwrap_or_default()
}
/// Who signs in where. It is created with what was typed before, and gets more when there is more.
pub fn book_file() -> PathBuf {
    crate::util::data_dir().join("servers.toml")
}
/// Everything about other computers that is known here.
pub fn look() -> Seen {
    let (status, ssh) = (status(), ssh());
    let book = book(&status, &ssh);
    (status, ssh, book)
}
type Looked = (Vec<Vec<String>>, Vec<std::time::SystemTime>);
fn book(status: &Status, ssh: &Ssh) -> Book {
    /// What the history was last looked through for, and how old it was.
    static LOOKED: Mutex<Option<Looked>> = Mutex::new(None);
    let read = || smooth_core::store::read(&book_file()).map(|t| logins::read(&t)).unwrap_or_default();
    let book = read();
    let missing = logins::missing(status, ssh, &book);
    if book.broken || missing.is_empty() {
        return book;
    }
    let files = histories();
    let now = Some((missing, files.iter().filter_map(|f| f.metadata().ok()?.modified().ok()).collect()));
    let mut looked = LOOKED.lock().unwrap();
    if *looked == now {
        return book;
    }
    let typed: Vec<Login> = files.iter().filter_map(|f| std::fs::read(f).ok()).flat_map(|b| logins::typed(&String::from_utf8_lossy(&b))).collect();
    let found = now.as_ref().map_or(vec![], |n| logins::learn(&n.0, &typed, &logins::known(status, ssh)));
    *looked = now;
    if found.is_empty() || add(&found).is_err() {
        return book;
    }
    read()
}
/// What was typed into PowerShell and Git Bash. `SMOOTH_TYPED` names another file, and automatic checks read no other.
fn histories() -> Vec<PathBuf> {
    if let Some(p) = std::env::var_os("SMOOTH_TYPED") {
        return vec![p.into()];
    }
    if std::env::var_os("SMOOTH_TEST").is_some() {
        return vec![];
    }
    [under("USERPROFILE", ".bash_history"), under("APPDATA", r"Microsoft\Windows\PowerShell\PSReadLine\ConsoleHost_history.txt")].into_iter().flatten().collect()
}
/// At the end of the file, so that nothing somebody wrote there is lost.
fn add(new: &[Login]) -> std::io::Result<()> {
    use std::io::Write;
    let file = book_file();
    let fresh = !file.exists();
    let text: String = new.iter().map(logins::entry).collect();
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(file)?;
    // In one go, or somebody could see half of it.
    f.write_all(format!("{}{text}", if fresh { logins::HEAD } else { "" }).as_bytes())
}
/// Open the file, with a place for this computer in it.
pub fn edit_book(want: Option<Login>) {
    let file = book_file();
    let book = smooth_core::store::read(&file).map(|t| logins::read(&t)).unwrap_or_default();
    let new = want.filter(|w| !book.broken && logins::find(&book.logins, &[&w.name]).is_none());
    if new.is_some() || !file.exists() {
        let _ = add(new.as_slice());
    }
    let notepad = under("SystemRoot", r"System32\notepad.exe").unwrap_or("notepad.exe".into());
    crate::util::run(&notepad.to_string_lossy(), &format!("\"{}\"", file.to_string_lossy()), false);
}
/// The one of Windows can be years behind the one that came with Git.
fn newest_ssh() -> Option<PathBuf> {
    let places = [("SystemRoot", r"System32\OpenSSH\ssh.exe"), ("ProgramFiles", r"OpenSSH\ssh.exe"), ("ProgramFiles", r"Git\usr\bin\ssh.exe"), ("LOCALAPPDATA", r"Programs\Git\usr\bin\ssh.exe")];
    let mut best = None;
    for p in places.iter().filter_map(|(var, rest)| under(var, rest)) {
        let new = ask(&p, &["-V"], Duration::from_secs(3)).map_or((0, 0), |a| machines::version(&a.2));
        if best.as_ref().is_none_or(|(old, _)| new > *old) {
            best = Some((new, p));
        }
    }
    best.map(|b| b.1)
}

/// Where our agent for keys listens. It is a socket of the kind Git's programs use among themselves.
fn socket() -> PathBuf {
    crate::util::data_dir().join("agent.sock")
}
/// Ask the agent something with the `ssh-add` that came with this `ssh`. `None`: nobody listens.
fn ssh_add(ssh: &Path, what: &str) -> Option<()> {
    let mut c = Command::new(ssh.with_file_name("ssh-add.exe"));
    // It fails too when there is an agent without keys, and says so on the other channel.
    let (ok, said, _) = run(c.arg(what).env("SSH_AUTH_SOCK", socket()), Duration::from_secs(3))?;
    (ok || said.contains("no identities")).then_some(())
}
/// The agent that came with Git, started if need be. It keeps what the user unlocks in memory and ends when they sign out of Windows; updates of Smooth do not touch it.
/// The one of Windows is not for this: it is switched off as a rule, and writes the keys down for good.
fn agent(ssh: &Path) -> Option<String> {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().ok()?;
    let (program, at) = (ssh.with_file_name("ssh-agent.exe"), socket());
    // Somebody who has an agent of their own has set it up the way they want it. And a socket has room for 107 characters.
    let ours = ssh.parent()?.ends_with(r"Git\usr\bin") && program.is_file() && std::env::var_os("SSH_AUTH_SOCK").is_none();
    let text = at.to_str().filter(|t| ours && t.len() < 100)?.replace('\\', "/");
    if ssh_add(ssh, "-l").is_none() {
        // What the last one left behind would be in the way.
        let _ = std::fs::remove_file(&at);
        Command::new(program).args(["-D", "-a", &text]).current_dir(ssh.parent()?).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).creation_flags(CREATE_NO_WINDOW.0).spawn().ok()?;
        let since = Instant::now();
        while ssh_add(ssh, "-l").is_none() {
            if since.elapsed() > Duration::from_secs(3) {
                return None;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
    }
    Some(text)
}
/// Lock the keys again.
pub fn forget_keys() {
    if socket().exists() {
        newest_ssh().and_then(|ssh| ssh_add(&ssh, "-D"));
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Opened {
    /// In Rex, whose window may be behind others, or not there at all.
    Rex,
    /// In a window of its own.
    Window,
    NoSsh,
    Failed,
}
pub const REX: &str = "rexapp.exe";
fn rex() -> Option<PathBuf> {
    under("LOCALAPPDATA", r"Superlogical\Rex\bin\rex.exe")
}
/// Sign in there, in a new window of Rex, or in the terminal Windows uses. The password or passphrase is a matter between `ssh` and the user.
/// `keep`: what they unlock stays unlocked for the next time.
pub fn terminal(name: &str, target: &str, key: &str, port: Option<u16>, keep: bool) -> Opened {
    let Some(program) = newest_ssh() else { return Opened::NoSsh };
    // One that is gone must not stop `ssh` from trying the others.
    let key = match key.strip_prefix("~/") {
        Some(rest) => under("USERPROFILE", rest),
        None => Some(PathBuf::from(key)).filter(|k| k.is_file()),
    };
    let key = key.map_or(String::new(), |k| k.to_string_lossy().replace('\\', "/"));
    let agent = keep.then(|| agent(&program)).flatten();
    machines::script(&program.to_string_lossy(), target, &key, port, agent.as_deref()).map_or(Opened::Failed, |s| window(name, &s))
}
/// A window that runs this script of PowerShell, which has no double quote in it.
fn window(name: &str, script: &str) -> Opened {
    let shell = under("SystemRoot", r"System32\WindowsPowerShell\v1.0\powershell.exe").unwrap_or("powershell.exe".into()).to_string_lossy().into_owned();
    let line = [&shell, "-NoLogo", "-NoProfile", "-Command", script];
    if let Some(rex) = rex() {
        // A window of the session that is there, or else a session.
        for how in [&["run", "--label", name][..], &["new", name]] {
            let args: Vec<&str> = how.iter().copied().chain(["--shell=none", "--"]).chain(line).collect();
            if ask(&rex, &args, Duration::from_secs(12)).is_some_and(|a| a.0) {
                return Opened::Rex;
            }
        }
    }
    // Not as a child: it would share our input and output, which are nobody's.
    if crate::util::run(&shell, &format!("{} \"{script}\"", line[1..4].join(" ")), false) {
        Opened::Window
    } else {
        Opened::Failed
    }
}

/// `boxd`, and the file it keeps the login in. `SMOOTH_BOXD` names another program, with that file next to it. Automatic checks leave the real one alone.
fn boxd() -> Option<(PathBuf, PathBuf)> {
    const LOGIN: &str = "credentials.json";
    if let Some(p) = std::env::var_os("SMOOTH_BOXD").map(PathBuf::from) {
        return Some((p.clone(), p.with_file_name(LOGIN)));
    }
    if std::env::var_os("SMOOTH_TEST").is_some() {
        return None;
    }
    let path = || std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join("boxd.exe")).find(|p| p.is_file());
    let exe = under("USERPROFILE", r".local\bin\boxd.exe").or_else(path)?;
    Some((exe, PathBuf::from(std::env::var_os("APPDATA")?).join("boxd").join(LOGIN)))
}
/// Let `boxd` do something. What it answers, or why it does not.
fn cloud(args: &[&str], time: Duration) -> Result<String, Boxd> {
    let (exe, login) = boxd().ok_or(Boxd::Missing)?;
    // Without a login it would open the browser, out of nowhere. The file is not read, only looked for.
    if !login.is_file() {
        return Err(Boxd::SignedOut);
    }
    // It counts how often it is used. This is not the user using it.
    match run(Command::new(exe).args(args).arg("--json").env("BOXD_TELEMETRY", "0"), time) {
        Some((true, said, _)) => Ok(said),
        Some((_, _, why)) => Err(clouds::reason(&why).map_or(Boxd::SignedOut, Boxd::Silent)),
        None => Err(Boxd::Silent(String::new())),
    }
}
pub fn clouds() -> Boxd {
    match cloud(&["machine", "list", "--region", "all"], Duration::from_secs(20)) {
        Ok(said) => clouds::list(&said).map_or(Boxd::Silent(String::new()), Boxd::Machines),
        Err(a) => a,
    }
}
/// `wake`, `hibernate` or `start` a machine.
pub fn cloud_do(verb: &str, id: &str) -> Result<(), Boxd> {
    cloud(&["machine", verb, id], Duration::from_secs(60)).map(|_| ())
}
/// Make a machine, and say what it is called. Without a name `boxd` thinks of one.
pub fn cloud_new(name: Option<&str>) -> Result<String, Boxd> {
    let args: Vec<&str> = ["machine", "new"].into_iter().chain(name).collect();
    clouds::made(&cloud(&args, Duration::from_secs(120))?).ok_or(Boxd::Silent(String::new()))
}
/// A shell on a machine, which wakes up for it.
pub fn cloud_terminal(id: &str) -> Opened {
    cloud_window(id, &["connect", id])
}
/// `boxd` asks in the browser who it is.
pub fn cloud_sign_in() -> Opened {
    cloud_window("boxd", &["auth", "login"])
}
fn cloud_window(name: &str, args: &[&str]) -> Opened {
    boxd().and_then(|(exe, _)| clouds::script(&exe.to_string_lossy(), args)).map_or(Opened::Failed, |s| window(name, &s))
}

/// Rex works on without a window. This brings one.
pub fn show_rex() {
    if let Some(rex) = rex() {
        ask(&rex, &["app"], Duration::from_secs(12));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nobody_waits_for_a_program_that_hangs() {
        let ping = under("SystemRoot", r"System32\ping.exe").unwrap();
        let since = Instant::now();
        assert_eq!(ask(&ping, &["-n", "20", "127.0.0.1"], Duration::from_millis(200)), None);
        assert!(since.elapsed() < Duration::from_secs(5));
        assert!(ask(&ping, &["-n", "1", "127.0.0.1"], Duration::from_secs(10)).is_some_and(|a| a.0 && a.1.contains("127.0.0.1")));
    }
    #[test]
    fn nobody_waits_for_what_a_program_leaves_behind() {
        let cmd = under("SystemRoot", r"System32\cmd.exe").unwrap();
        let since = Instant::now();
        let a = ask(&cmd, &["/c", "echo done& start /b ping -n 8 127.0.0.1"], Duration::from_secs(5)).unwrap();
        assert!(a.0 && a.1.starts_with("done"), "{a:?}");
        assert!(since.elapsed() < Duration::from_secs(4));
    }
    /// `SMOOTH_HOME=folder cargo test -p smooth-platform -- --ignored --nocapture an_agent`
    #[test]
    #[ignore = "leaves an agent running, and needs Git"]
    fn an_agent_is_started_once() {
        let ssh = newest_ssh().unwrap();
        // Something dead is in its place.
        let _ = std::fs::write(socket(), "");
        let many: Vec<_> = (0..3)
            .map(|_| {
                std::thread::spawn({
                    let ssh = ssh.clone();
                    move || agent(&ssh)
                })
            })
            .collect();
        let all: Vec<_> = many.into_iter().map(|t| t.join().unwrap().expect("an agent")).collect();
        assert!(all.iter().all(|a| *a == all[0]) && ssh_add(&ssh, "-l").is_some());
        println!("{}", machines::script(&ssh.to_string_lossy(), "ada@web", "C:/key", Some(22), Some(&all[0])).unwrap());
        forget_keys();
    }
    /// `cargo test -p smooth-platform -- --ignored --nocapture who_is_there`
    #[test]
    #[ignore = "asks the network of this computer"]
    fn who_is_there() {
        println!("{:?}", newest_ssh());
        let seen = look();
        for m in machines::list(&seen.0, &seen.1, &[], &seen.2) {
            println!("{m:?}");
        }
        println!("{:?}", clouds());
    }
}
