//! Work done away from the interface: files, network, pictures. Each job sends its result back.
use smooth_core::agents::Agent;
use smooth_core::clouds::Boxd;
use smooth_core::color::Color;
use smooth_core::credits::{self, Service};
use smooth_core::date::{self, Date};
use smooth_core::feeds::{self, Town, Weather};
use smooth_core::i18n::tr;
use smooth_core::ics::{self, Event};
use smooth_core::removal::Remove;
use smooth_core::servers::{Pairing, Server};
use smooth_core::stash::{is_shot, Picture, StashKind};
use smooth_core::usage::{self, Plan};
use smooth_platform as os;
use smooth_platform::image::Pixels;
use smooth_platform::servers::Trouble;
use smooth_platform::util::{data_dir, hwnd, thread, to_local};
use smooth_platform::Post;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

/// Everything that arrives from other threads.
pub enum Msg {
    /// Words from `smoothctl`, and where the answer goes.
    Remote(Vec<String>, Sender<String>),
    Key(os::keys::Key),
    Track(Option<os::media::Track>),
    Players(Vec<os::media::Player>),
    Levels([f32; os::audio::BANDS]),
    Sound(os::audio::Sound),
    Net(os::net::Net),
    Screens(Vec<os::power::Screen>),
    Schemes((Option<os::power::Mode>, Vec<os::power::Plan>)),
    InUse(os::privacy::InUse),
    Notes(os::notify::Event),
    Tray(os::tray::Event),
    Windows(os::wins::Change),
    Stats(os::stats::Stats, Option<Vec<os::stats::Process>>),
    Copied(Copied),
    /// The pointer moves with something dragged out of the stash.
    Dragged,
    /// It has been let go; `true` when somebody took it.
    Taken(bool),
    Icon(String, Option<Pixels>),
    /// The id and the name of an app that is gone, or what went wrong.
    Uninstalled(String, String, Result<(), String>),
    Apps(Vec<os::apps::App>),
    /// Installed apps changed on this computer.
    AppsChanged,
    /// What is pinned to the Windows taskbar.
    Pins(Vec<smooth_core::tasks::Shortcut>),
    Name(String, String),
    Recent(Vec<(String, String)>),
    Files(String, Vec<os::files::Hit>),
    Weather(Option<Weather>),
    Towns(Vec<Town>),
    Events(Vec<Event>),
    /// Whose calendar, the calendar, and whether private repositories are in it.
    Github(String, Vec<(Date, u8, u32)>, bool),
    Limits(Vec<Plan>, Found),
    Release(crate::update::Answer),
    /// How much of the new version is here, 0–1.
    Fetched(f32),
    /// It is in place, or what went wrong.
    Updated(Result<(), String>),
    /// The threads of T3 Code, if they could be read.
    Agents(Option<Vec<Agent>>),
    /// Those of a server, by its id.
    Server(String, Result<Vec<Agent>, Trouble>),
    Paired(Result<Server, Trouble>),
    /// Who is there in the network of Tailscale, and what `ssh` knows.
    Machines(os::machines::Seen),
    /// Tailscale was switched, or says why not.
    Switched(Result<(), String>),
    /// The machines rented from boxd.
    Clouds(Boxd),
    /// One of them was told to do something, or nothing came of it.
    Cloud(String, Result<(), Boxd>),
    /// A new one, by its name.
    CloudNew(Result<String, Boxd>),
    /// A terminal was asked for on the computer of this name.
    Terminal(String, os::machines::Opened),
    /// A small picture of the desktop, its colour, and blurred ones for glass, by screen.
    Wallpaper(Pixels, Option<Color>, Vec<(isize, Pixels)>),
    Wallpapers(Vec<String>),
    ChosenIcon(String, String),
    /// Colour under the pointer while picking; `true` when it was clicked.
    Picked(Option<(Color, i32, i32, bool)>),
}

/// A way back to the interface's thread, which it wakes up.
#[derive(Clone)]
pub struct Link {
    tx: Sender<Msg>,
    host: isize,
    woken: Arc<AtomicBool>,
}
impl Link {
    pub fn new(host: isize) -> (Link, Receiver<Msg>) {
        let (tx, rx) = channel();
        (Link { tx, host, woken: Default::default() }, rx)
    }
    pub fn send(&self, m: Msg) {
        let _ = self.tx.send(m);
        // One wake-up is enough for any number of messages.
        if !self.woken.swap(true, SeqCst) {
            unsafe {
                let _ = PostMessageW(Some(hwnd(self.host)), crate::win::WAKE, WPARAM(0), LPARAM(0));
            }
        }
    }
    /// Call before reading the messages.
    pub fn awake(&self) {
        self.woken.store(false, SeqCst);
    }
    pub fn post<T: 'static>(&self, wrap: fn(T) -> Msg) -> Post<T> {
        let me = Mutex::new(self.clone());
        Arc::new(move |v| me.lock().unwrap().send(wrap(v)))
    }
}

/// Loads pictures. Windows takes some 35 ms for one icon of a store app, hence several threads.
pub struct Loader(Sender<(String, Option<isize>)>);
impl Loader {
    pub fn new(link: &Link) -> Loader {
        let (tx, rx) = channel::<(String, Option<isize>)>();
        let rx = Arc::new(Mutex::new(rx));
        for _ in 0..4 {
            let (rx, link) = (rx.clone(), link.clone());
            thread("pictures", move || loop {
                let Ok((key, window)) = rx.lock().unwrap().recv() else { return };
                let p = crate::icons::load(&key, window);
                link.send(Msg::Icon(key, p));
            });
        }
        Loader(tx)
    }
    pub fn load(&self, key: String, window: Option<isize>) {
        let _ = self.0.send((key, window));
    }
}

pub struct Copied {
    pub kind: StashKind,
    pub picture: Option<Picture>,
    /// A small version of a screenshot, to show at once.
    pub small: Option<Pixels>,
}

/// Reads what was copied, when told that something was. Programs may take their time to hand it over,
/// and a big picture takes a while to save.
pub fn clips(link: &Link) -> Sender<()> {
    let (tx, rx) = channel::<()>();
    let link = link.clone();
    thread("clipboard", move || {
        let mut sequence = 0;
        while rx.recv().is_ok() {
            // Of several in a row only the last is still there.
            while rx.try_recv().is_ok() {}
            // What we copied ourselves is already where it belongs.
            if os::clipboard::owner() == link.host {
                continue;
            }
            // Asked first: the program may be gone once its picture has been read.
            let from = os::clipboard::owner_program().unwrap_or_default();
            let plain = |kind| Some(Copied { kind, picture: None, small: None });
            let c = os::clipboard::read_changed(0, &mut sequence).and_then(|c| match c {
                os::clipboard::Clip::Text(t) => plain(StashKind::Text(t)),
                os::clipboard::Clip::Files(f) => plain(StashKind::Files(f)),
                os::clipboard::Clip::Image(p) => keep_picture(&p, None, &from),
                os::clipboard::Clip::Png(b) => keep_picture(&os::image::decode(&b, 0).ok()?, Some(&b), &from),
            });
            if let Some(c) = c {
                link.send(Msg::Copied(c));
            }
        }
    });
    tx
}
/// The longer side of a picture that is looked at closely.
pub const BIG: u32 = 720;
/// Save a picture that was copied. It gets a name that says something wherever it is dragged to, in a
/// folder of its own.
fn keep_picture(p: &Pixels, png: Option<&[u8]>, from: &str) -> Option<Copied> {
    let shot = is_shot(from, os::keys::since_snip());
    let dir = data_dir().join("stash");
    // The same picture gets the same name, so copying it twice keeps it once.
    let sum = p.bgra.as_chunks::<8>().0.iter().fold(p.w as u64 * 31 + p.h as u64, |h, c| (h.rotate_left(5) ^ u64::from_le_bytes(*c)).wrapping_mul(0x517c_c1b7_2722_0a95));
    let own = dir.join(format!("{sum:016x}"));
    // Versions before 0.4 had no folders.
    let old = own.with_extension("png");
    let there = || std::fs::read_dir(&own).ok()?.flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|e| e == "png"));
    let path = match Some(old).filter(|o| o.exists()).or_else(there) {
        Some(p) => p,
        None => {
            std::fs::create_dir_all(&own).ok()?;
            let what = if shot { tr("Screenshot") } else { tr("Picture") };
            let path = own.join(format!("{what} {}.png", date::stamp(os::util::local_now())));
            match png {
                Some(b) => smooth_core::store::write_atomic(&path, b).ok()?,
                None => os::image::save_png(&path, p).ok()?,
            }
            path
        }
    };
    let k = (BIG as f32 / p.w.max(p.h) as f32).min(1.0);
    Some(Copied {
        picture: Some(Picture { w: p.w, h: p.h, bytes: path.metadata().map_or(0, |m| m.len()), shot }),
        small: shot.then(|| p.shrink((p.w as f32 * k) as u32, (p.h as f32 * k) as u32)),
        kind: StashKind::Image(path.to_string_lossy().into_owned()),
    })
}

#[derive(Clone, Copy)]
pub struct StatsAsk {
    pub disks: bool,
    pub disk_activity: bool,
    pub top: Option<bool>,
}

/// Measures the computer when asked: `Some(true)` also lists what takes the most memory, `Some(false)` processor.
pub fn stats(link: &Link) -> Sender<StatsAsk> {
    let (tx, rx) = channel::<StatsAsk>();
    let link = link.clone();
    thread("stats", move || {
        let mut s = os::stats::Sampler::default();
        while let Ok(mut ask) = rx.recv() {
            while let Ok(next) = rx.try_recv() {
                ask = next;
            }
            let now = s.sample(ask.disks, ask.disk_activity);
            let list = match ask.top {
                Some(m) => Some(s.top(6, m)),
                None => {
                    s.clear_top();
                    None
                }
            };
            link.send(Msg::Stats(now, list));
        }
    });
    tx
}

static APPS: AtomicU64 = AtomicU64::new(0);
pub fn apps(link: &Link) {
    let link = link.clone();
    let turn = APPS.fetch_add(1, SeqCst) + 1;
    thread("apps", move || {
        // Quick to read, so the bar does not wait for the list of apps to have its pins.
        link.send(Msg::Pins(os::apps::taskbar_pins()));
        let mut v = os::apps::installed();
        for g in os::apps::steam() {
            // Keep the Start shortcut and let the manifest supply the game folder.
            if let Some(a) = v.iter_mut().find(|a| smooth_core::tasks::same_steam_game(&a.id, &a.name, &g.id, &g.name)) {
                if a.id == g.id && a.place.is_empty() {
                    a.place = g.place;
                }
            } else {
                v.push(g);
            }
        }
        v.sort_by_key(|a| a.name.chars().flat_map(|c| smooth_core::search::fold(c).to_lowercase()).collect::<String>());
        // A newer scan has started in the meantime.
        if APPS.load(SeqCst) == turn {
            link.send(Msg::Apps(v));
        }
    });
}
/// Remove an app, and tell when it is gone. An uninstaller asks questions and starts others to do the
/// work, so what counts is the list of Windows. After ten minutes nobody waits any more.
pub fn uninstall(link: &Link, a: os::apps::App) {
    let link = link.clone();
    thread("uninstall", move || {
        let there = || match &a.remove {
            Remove::Entry(e) => os::apps::listed(e),
            Remove::Steam(_) => os::apps::steam().iter().any(|g| g.id == a.id),
            _ => false,
        };
        let done = match os::apps::uninstall(&a.remove) {
            Ok(false) => return,
            Ok(true) => {
                let mut turns = 0;
                while there() {
                    turns += 1;
                    if turns > 300 {
                        return;
                    }
                    std::thread::sleep(Duration::from_secs(2));
                }
                Ok(())
            }
            Err(e) => Err(e),
        };
        link.send(Msg::Uninstalled(a.id, a.name, done));
    });
}
pub fn describe(link: &Link, exe: String) {
    let link = link.clone();
    thread("name", move || {
        let name = os::wins::describe(&exe);
        link.send(Msg::Name(exe, name));
    });
}
pub fn recent(link: &Link) {
    let link = link.clone();
    thread("recent", move || link.send(Msg::Recent(os::apps::recent(6))));
}
pub fn wallpapers(link: &Link) {
    let link = link.clone();
    thread("wallpapers", move || link.send(Msg::Wallpapers(os::wallpaper::choices(60))));
}

static QUERY: AtomicU64 = AtomicU64::new(0);
pub fn files(link: &Link, query: String) {
    let link = link.clone();
    let turn = QUERY.fetch_add(1, SeqCst) + 1;
    thread("files", move || {
        const MAX: usize = 8;
        // Something else may be typed in the meantime.
        let current = || QUERY.load(SeqCst) == turn;
        let mut hits = os::files::search(&query, MAX).unwrap_or_default();
        if current() {
            link.send(Msg::Files(query.clone(), hits.clone()));
        }
        if hits.len() < MAX && current() {
            let more = os::files::elsewhere(&query, MAX - hits.len());
            if !more.is_empty() && current() {
                hits.extend(more);
                link.send(Msg::Files(query, hits));
            }
        }
    });
}

pub fn weather(link: &Link, t: &Town) {
    let url = format!(
        "https://api.open-meteo.com/v1/forecast?latitude={:.3}&longitude={:.3}&current=temperature_2m,apparent_temperature,relative_humidity_2m,wind_speed_10m,weather_code,is_day&hourly=temperature_2m,weather_code,precipitation_probability&daily=weather_code,temperature_2m_max,temperature_2m_min&timezone=auto&forecast_days=7",
        t.lat, t.lon
    );
    let link = link.clone();
    thread("weather", move || link.send(Msg::Weather(os::web::get(&url).ok().and_then(|j| feeds::weather(&j)))));
}
/// Questions of `smoothctl`. The thread sleeps until one comes.
pub fn remote(link: &Link) {
    use smooth_core::remote::{answer, pipe, words};
    let link = link.clone();
    os::pipe::serve(pipe(&data_dir().to_string_lossy()), move |line| match words(line) {
        Ok(w) => {
            let (tx, rx) = channel();
            link.send(Msg::Remote(w, tx));
            rx.recv_timeout(Duration::from_secs(10)).unwrap_or_else(|_| answer(&Err("busy; it may still be done in a moment".into()), None))
        }
        Err(e) => answer(&Err(e), None),
    });
}
pub fn towns(link: &Link, name: &str) {
    // It knows `zh`, but not `zh-tw`.
    let lang = smooth_core::i18n::language_code().split('-').next().unwrap_or("en");
    let url = format!("https://geocoding-api.open-meteo.com/v1/search?count=6&language={lang}&name={}", smooth_core::search::encode(name));
    let link = link.clone();
    thread("towns", move || link.send(Msg::Towns(os::web::get(&url).map(|j| feeds::towns(&j)).unwrap_or_default())));
}
/// Calendars from last year to next year; a calendar that cannot be fetched keeps its last copy.
pub fn calendars(link: &Link, urls: Vec<String>) {
    let link = link.clone();
    thread("calendars", move || {
        let today = Date::of(os::util::local_now());
        let dir = data_dir().join("calendars");
        let _ = std::fs::create_dir_all(&dir);
        let mut all = vec![];
        for u in &urls {
            let copy = dir.join(format!("{:016x}.ics", hash(u)));
            let text = match os::web::get(u) {
                Ok(t) if t.contains("BEGIN:VCALENDAR") => {
                    let _ = smooth_core::store::write_atomic(&copy, t.as_bytes());
                    t
                }
                _ => std::fs::read_to_string(&copy).unwrap_or_default(),
            };
            all.extend(ics::events(&text, today.add(-60), today.add(370), &to_local));
        }
        all.sort_by_key(|e| e.start);
        link.send(Msg::Events(all));
    });
}
fn hash(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3))
}
/// The calendar of whoever is signed in to `gh`, private repositories included, if that is `user`.
fn github_whole(user: &str) -> Option<Vec<(Date, u8, u32)>> {
    let ask = |query: &str, vars: &[(&str, &str)]| {
        let mut args = vec!["graphql".to_string(), "-f".into(), format!("query={query}")];
        args.extend(vars.iter().flat_map(|(k, v)| ["-f".to_string(), format!("{k}={v}")]));
        let args: Vec<&str> = args.iter().map(|a| a.as_str()).collect();
        // There are many questions, and one that got lost must not cost all the answers.
        let answer = (0..3).find_map(|i| {
            std::thread::sleep(Duration::from_secs(i * 2));
            crate::update::gh(&args)
        });
        Some(String::from_utf8_lossy(&answer?).into_owned())
    };
    let mut v = feeds::viewer(&ask(feeds::VIEWER, &[])?)?;
    if !v.login.eq_ignore_ascii_case(user) {
        return None;
    }
    if v.whole {
        return Some(v.days);
    }
    let first = v.days.first()?.0;
    let since = format!("{:04}-{:02}-{:02}T00:00:00Z", first.y, first.m, first.d);
    let base = [("id", v.id.as_str()), ("since", since.as_str())];
    let commits = || {
        let (mut at, mut more) = feeds::commits(&ask(feeds::COMMITS, &base)?)?;
        // A repository with more commits than this in a year is written by a machine.
        for _ in 0..200 {
            let Some((repo, after)) = more.pop() else { break };
            let (a, m) = feeds::commits(&ask(feeds::MORE_COMMITS, &[base[0], base[1], ("repo", &repo), ("after", &after)])?)?;
            at.extend(a);
            more.extend(m);
        }
        Some(at)
    };
    let opened = |query: &str| {
        let (mut at, mut next) = feeds::opened(&ask(query, &[])?, first.at(0))?;
        for _ in 0..200 {
            let Some(after) = next else { break };
            let (a, n) = feeds::opened(&ask(query, &[("after", &after)])?, first.at(0))?;
            at.extend(a);
            next = n;
        }
        Some(at)
    };
    let at: Vec<i64> = std::thread::scope(|s| {
        let (pulls, issues) = (s.spawn(|| opened(feeds::PULLS)), s.spawn(|| opened(feeds::ISSUES)));
        let commits = commits();
        Some([commits?, pulls.join().ok()??, issues.join().ok()??].concat())
    })?;
    let on: Vec<Date> = at.into_iter().map(|t| Date::of(to_local(t))).collect();
    feeds::add_commits(&mut v.days, &on);
    Some(v.days)
}
/// `shown`: what is there already, and whether private repositories are in it.
pub fn github(link: &Link, cfg: &smooth_core::config::Feeds, shown: Option<bool>) {
    let (user, private) = (cfg.github.clone(), cfg.github_private);
    if user.is_empty() || !user.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return;
    }
    let url = format!("https://github.com/users/{user}/contributions");
    let link = link.clone();
    thread("github", move || {
        let public = || {
            if let Ok(t) = os::web::get(&url) {
                link.send(Msg::Github(user.clone(), feeds::contributions(&t), false));
            }
        };
        // Going through the private repositories takes a while, so there is something to see before.
        if shown.is_none() {
            public();
        }
        // Without an answer now, there may be one soon. The next regular look is an hour away.
        let whole = || {
            [0, 60, 300].into_iter().find_map(|wait| {
                std::thread::sleep(Duration::from_secs(wait));
                github_whole(&user)
            })
        };
        match private.then(whole).flatten() {
            Some(days) => link.send(Msg::Github(user.clone(), days, true)),
            // Better the whole count of an hour ago than half of today's.
            None if shown == Some(false) => public(),
            None => {}
        }
    });
}

/// Where the status line command leaves what Claude Code told it.
pub fn claude_file() -> PathBuf {
    data_dir().join("claude.json")
}
fn age(p: &std::path::Path) -> Option<i64> {
    Some(p.metadata().ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as i64)
}
/// What the search for limits came upon.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found {
    /// A change to local sign-in state can mean a different account.
    pub codex_since: Option<i64>,
    /// Accounts T3 Code knows; `None` when it is not on this PC.
    pub t3: Option<usize>,
    /// The Claude app writes its limits down here.
    pub claude: bool,
    /// Accounts in each source of one's own.
    pub own: Vec<usize>,
    /// Services that were asked for what is left, and whether they have answered.
    pub credits: Vec<(&'static str, bool)>,
    /// Services whose key other programs keep on this computer, and where.
    pub keys: Vec<(&'static str, &'static str)>,
}

/// A key somebody else has put on this computer. It is only used once the user says so.
fn key_around(s: &Service) -> Option<(String, &'static str)> {
    if s.header.is_empty() {
        return Some((String::new(), "GitHub CLI"));
    }
    if let Some(k) = s.vars.iter().find_map(|v| Some(credits::key(&std::env::var(v).ok()?)?.to_string())) {
        return Some((k, "Windows"));
    }
    let home = PathBuf::from(std::env::var_os("USERPROFILE")?);
    [(r".pi\agent\auth.json", "Pi"), (r".local\share\opencode\auth.json", "OpenCode")].into_iter().find_map(|(p, name)| Some((s.key_in(&std::fs::read_to_string(home.join(p)).ok()?)?, name)))
}
/// What is left at a service, asked for at most every five minutes. An old answer is better than none.
fn credit(s: &'static Service) -> (Option<Plan>, bool) {
    type Kept = (&'static str, String, Instant, Option<Plan>, bool);
    static KEPT: Mutex<Vec<Kept>> = Mutex::new(vec![]);
    let Some(key) = os::secrets::load(s.id).or_else(|| Some(key_around(s)?.0)) else { return (None, false) };
    let old = KEPT.lock().unwrap().iter().find(|k| k.0 == s.id && k.1 == key).cloned();
    if let Some(k) = old.as_ref().filter(|k| k.2.elapsed().as_secs() < 290) {
        return (k.3.clone(), k.4);
    }
    let text = match s.header {
        "" => crate::update::gh(&[s.url]).map(|b| String::from_utf8_lossy(&b).into_owned()),
        h => os::web::get_with(s.url, &format!("{h}{key}")).ok(),
    };
    let new = text.and_then(|t| s.plan(&t, os::util::now()));
    let ok = new.is_some();
    let plan = new.or(old.and_then(|k| k.3));
    let mut kept = KEPT.lock().unwrap();
    kept.retain(|k| k.0 != s.id);
    kept.push((s.id, key, Instant::now(), plan.clone(), ok));
    (plan, ok)
}

/// Where T3 Code keeps the state of its providers, one file for each.
fn t3_files() -> Option<Vec<PathBuf>> {
    let dir = std::fs::read_dir(os::agents::root()?.join("caches")).ok()?;
    let mut v: Vec<_> = dir.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "json")).collect();
    v.sort();
    Some(v)
}
pub fn agents(link: &Link) {
    let link = link.clone();
    thread("agents", move || {
        let root = os::agents::root();
        let own = root.as_deref().and_then(os::agents::own_id).unwrap_or_default();
        let rows = root.and_then(|r| os::agents::read(&r));
        link.send(Msg::Agents(rows.map(|r| smooth_core::agents::agents(&r, &own, ""))));
    });
}
pub fn server(link: &Link, s: &Server) {
    let (link, s) = (link.clone(), s.clone());
    thread("server", move || {
        let rows = os::servers::read(&s, os::agents::DAYS);
        link.send(Msg::Server(s.id.clone(), rows.map(|r| smooth_core::agents::agents(&r, &s.id, &s.name))));
    });
}
pub fn machines(link: &Link) {
    let link = link.clone();
    thread("machines", move || link.send(Msg::Machines(os::machines::look())));
}
pub fn tailscale(link: &Link, on: bool) {
    let link = link.clone();
    thread("tailscale", move || link.send(Msg::Switched(os::machines::switch(on))));
}
pub fn terminal(link: &Link, name: String, target: String, key: String, port: Option<u16>, keep: bool) {
    let link = link.clone();
    thread("terminal", move || {
        let how = os::machines::terminal(&name, &target, &key, port, keep);
        link.send(Msg::Terminal(name, how));
    });
}
pub fn forget_keys() {
    thread("keys", os::machines::forget_keys);
}
pub fn clouds(link: &Link) {
    let link = link.clone();
    thread("clouds", move || link.send(Msg::Clouds(os::machines::clouds())));
}
pub fn cloud(link: &Link, verb: &'static str, id: String) {
    let link = link.clone();
    thread("cloud", move || {
        let r = os::machines::cloud_do(verb, &id);
        link.send(Msg::Cloud(id, r));
    });
}
pub fn cloud_new(link: &Link, name: Option<String>) {
    let link = link.clone();
    thread("cloud", move || link.send(Msg::CloudNew(os::machines::cloud_new(name.as_deref()))));
}
/// A terminal on this machine, or one to sign in to boxd.
pub fn cloud_terminal(link: &Link, id: Option<String>) {
    let link = link.clone();
    thread("terminal", move || {
        let how = id.as_deref().map_or_else(os::machines::cloud_sign_in, os::machines::cloud_terminal);
        link.send(Msg::Terminal(id.unwrap_or("boxd".into()), how));
    });
}
pub fn pair(link: &Link, p: Pairing) {
    let link = link.clone();
    thread("pair", move || {
        let own = os::agents::root().and_then(|r| os::agents::own_id(&r));
        link.send(Msg::Paired(os::servers::pair(&p, own.as_deref())));
    });
}
/// Reads the limits the tools left on this computer, and whatever else the settings name.
pub fn limits(link: &Link, cfg: &smooth_core::config::Ai) {
    let (link, cfg) = (link.clone(), cfg.clone());
    thread("limits", move || {
        let f = claude_file();
        let app = claude_app_file();
        let claude = app.is_some();
        let mut all = vec![];
        if cfg.claude {
            all.extend(std::fs::read_to_string(&f).ok().and_then(|t| usage::claude(&t, age(&f)?)));
            all.extend(app.and_then(claude_app));
        }
        let home = cfg.codex.then(codex_home).flatten();
        let codex_since = home.as_ref().and_then(|p| age(&p.join("auth.json")));
        if let Some(home) = &home {
            all.extend(codex(home.join("sessions"), codex_since));
        }
        let files = t3_files();
        let mut t3: Vec<Plan> = files.iter().flatten().filter_map(|f| usage::t3(&std::fs::read_to_string(f).ok()?)).collect();
        // It reads all accounts together, so one that stayed behind was removed there.
        let newest = t3.iter().map(|p| p.seen).max().unwrap_or(0);
        t3.retain(|p| p.seen > newest - 86400);
        let keys = credits::SERVICES.iter().filter(|s| !cfg.credits.iter().any(|c| c == s.id)).filter_map(|s| Some((s.id, key_around(s)?.1))).collect();
        let mut found = Found { codex_since, t3: files.map(|_| t3.len()), claude, keys, ..Default::default() };
        if cfg.t3 {
            all.extend(t3);
        }
        for s in &cfg.sources {
            let own = match s.starts_with("https://") {
                true => usage::own(&fetched(s), s, os::util::now()),
                false => std::fs::read_to_string(s).map(|t| usage::own(&t, s, age(s.as_ref()).unwrap_or(0))).unwrap_or_default(),
            };
            found.own.push(own.len());
            all.extend(own);
        }
        // All at once: one that does not answer must not hold up the rest.
        std::thread::scope(|scope| {
            let asked: Vec<_> = cfg.credits.iter().filter_map(|id| credits::find(id)).map(|s| (s, scope.spawn(move || credit(s)))).collect();
            for (s, job) in asked {
                let (plan, ok) = job.join().unwrap_or_default();
                found.credits.push((s.id, ok));
                all.extend(plan);
            }
        });
        all = usage::merge(all);
        // Claude and Codex first, accounts of one service together.
        let maker: Vec<String> = all.iter().map(|p| p.maker.clone()).collect();
        all.sort_by_key(|p| match p.id.as_str() {
            "claude" => 0,
            "codex" => 1,
            _ => 2 + maker.iter().position(|m| *m == p.maker).unwrap_or(0),
        });
        // A slow custom source may have kept this worker alive across an account switch.
        if home.as_ref().and_then(|p| age(&p.join("auth.json"))) == codex_since {
            link.send(Msg::Limits(all, found));
        }
    });
}
/// A page, asked for at most every five minutes.
fn fetched(url: &str) -> String {
    static KEPT: Mutex<Vec<(String, Instant, String)>> = Mutex::new(vec![]);
    let mut kept = KEPT.lock().unwrap();
    if let Some(k) = kept.iter().find(|k| k.0 == url && k.1.elapsed().as_secs() < 290) {
        return k.2.clone();
    }
    let text = os::web::get(url).unwrap_or_default();
    kept.retain(|k| k.0 != url);
    kept.push((url.into(), Instant::now(), text.clone()));
    text
}
type Dated = (std::time::SystemTime, PathBuf);
/// In the folder of the Claude app: there is one for each edition of it.
fn claude_app_file() -> Option<Dated> {
    const NAME: &str = "plan-usage-history.json";
    let dir = |v: &str| std::env::var_os(v).map(PathBuf::from);
    let editions = std::fs::read_dir(dir("LOCALAPPDATA")?.join("Claude-Data")).into_iter().flatten().flatten().map(|e| e.path());
    let files = editions.chain(dir("APPDATA").map(|d| d.join("Claude"))).map(|d| d.join(NAME));
    files.filter_map(|f| Some((f.metadata().ok()?.modified().ok()?, f))).max_by_key(|f| f.0)
}
fn claude_app(f: Dated) -> Option<Plan> {
    // It is written a few times an hour and looked at more often.
    static KEPT: Mutex<Option<(Dated, String)>> = Mutex::new(None);
    let mut kept = KEPT.lock().unwrap();
    if kept.as_ref().is_none_or(|k| k.0 != f) {
        let text = std::fs::read_to_string(&f.1).ok()?;
        *kept = Some((f, text));
    }
    usage::claude_app(&kept.as_ref()?.1, os::util::now())
}
fn codex_home() -> Option<PathBuf> {
    std::env::var_os("CODEX_HOME").filter(|p| !p.is_empty()).map(PathBuf::from).or_else(|| Some(PathBuf::from(std::env::var_os("USERPROFILE")?).join(".codex")))
}
fn codex(root: PathBuf, since: Option<i64>) -> Option<Plan> {
    use std::io::{Read, Seek, SeekFrom};
    // Year, month, day: the newest folders are the last ones by name.
    let newest = |p: &PathBuf| {
        let mut v: Vec<PathBuf> = std::fs::read_dir(p).into_iter().flatten().flatten().map(|e| e.path()).collect();
        v.sort();
        v.reverse();
        v
    };
    let days = newest(&root).into_iter().take(2).flat_map(|y| newest(&y).into_iter().take(2)).flat_map(|m| newest(&m).into_iter().take(4));
    let mut files: Vec<_> = days.take(6).flat_map(|d| newest(&d)).filter_map(|f| Some((age(&f)?, f))).collect();
    files.sort_by_key(|f| std::cmp::Reverse(f.0));
    files.truncate(5);
    usage::newest_codex(&files, since, |f| {
        // The limits are repeated all the time, so the end of the file is enough.
        let mut f = std::fs::File::open(f).ok()?;
        let len = f.metadata().ok()?.len();
        f.seek(SeekFrom::Start(len.saturating_sub(512 << 10))).ok()?;
        let mut b = vec![];
        f.read_to_end(&mut b).ok()?;
        Some(b)
    })
}

/// `screens`: the ones that need a blurred picture, as id, x, y, width, height.
pub fn wallpaper(link: &Link, main: (i32, i32), screens: Vec<(isize, i32, i32, i32, i32)>) {
    let link = link.clone();
    thread("wallpaper", move || {
        let small = os::wallpaper::pixels(&os::wallpaper::current(main.0, main.1), 320, 180);
        let accent = smooth_core::color::accent(&small.rgba());
        let blurred = screens
            .into_iter()
            .map(|(id, x, y, w, h)| {
                let mut p = os::wallpaper::pixels(&os::wallpaper::current(x + w / 2, y + h / 2), (w / 8).max(1) as u32, (h / 8).max(1) as u32);
                p.blur(9);
                (id, p)
            })
            .collect();
        link.send(Msg::Wallpaper(small, accent, blurred));
    });
}

/// Let the user choose a picture for an app.
pub fn choose_icon(link: &Link, id: String) {
    let link = link.clone();
    thread("icon", move || {
        if let Some(p) = crate::pick::file() {
            link.send(Msg::ChosenIcon(id, p));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    /// `SMOOTH_GITHUB=name cargo test -- --ignored --nocapture`
    #[test]
    #[ignore = "needs gh, signed in"]
    fn asks_github() {
        let days = github_whole(&std::env::var("SMOOTH_GITHUB").unwrap()).unwrap();
        println!("{} contributions, last week {:?}", days.iter().map(|d| d.2).sum::<u32>(), &days[days.len().saturating_sub(7)..]);
        let (plan, ok) = credit(credits::find("copilot").unwrap());
        println!("{plan:?}");
        assert!(ok && github_whole("somebody-else").is_none());
    }
}
