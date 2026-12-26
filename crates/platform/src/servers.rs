//! Talking to T3 Code on another computer.
use crate::sign::{hash, once, Key};
use crate::{secrets, util, web};
use smooth_core::agents::Row;
use smooth_core::servers::*;
use windows::core::{Error, Result};
use windows::Win32::Foundation::E_FAIL;

/// Why there are no threads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// It cannot be reached, which may pass.
    Silent,
    /// The session was ended there, or not used for a month.
    Ended,
    /// It is this computer, whose threads are known already.
    Own,
}

fn name(id: &str) -> String {
    format!("t3/{id}")
}
pub fn forget(id: &str) {
    secrets::forget(&name(id));
}
fn keep(id: &str, s: &Session) -> Result<()> {
    secrets::save(&name(id), &s.text())
}

fn why(e: Error) -> Trouble {
    if web::refused(&e) {
        Trouble::Ended
    } else {
        Trouble::Silent
    }
}

/// The headers that prove a request comes from here.
fn proven(key: &Key, method: &str, url: &str, token: Option<&str>) -> Result<String> {
    let text = proof(method, url, key.public(), &once(), util::now(), token.map(|t| hash(t.as_bytes())).as_ref().map(|h| &h[..]));
    let line = format!("DPoP: {text}.{}", base64url(&key.sign(text.as_bytes())?));
    Ok(token.map_or(line.clone(), |t| format!("{line}\r\nAuthorization: DPoP {t}")))
}
fn trade(key: &Key, address: &str, form: &str) -> Result<Session> {
    let url = format!("{address}{TOKEN}");
    let head = format!("{}\r\nContent-Type: application/x-www-form-urlencoded", proven(key, "POST", &url, None)?);
    let answer = web::call(&url, &head, Some(form))?;
    let (token, until) = token(&answer, util::now()).ok_or_else(|| Error::from(E_FAIL))?;
    Ok(Session { key: key.hex(), token, until })
}

/// Connect a server with a link of its own. The link is good for one time. `own`: what T3 Code calls this computer.
pub fn pair(p: &Pairing, own: Option<&str>) -> std::result::Result<Server, Trouble> {
    let answer = web::call(&format!("{}{ABOUT}", p.address), "", None).map_err(|_| Trouble::Silent)?;
    let server = about(&answer, &p.address).ok_or(Trouble::Silent)?;
    if own == Some(&server.id) {
        return Err(Trouble::Own);
    }
    let session = Key::new().and_then(|k| trade(&k, &p.address, &first(&p.code))).map_err(why)?;
    keep(&server.id, &session).map_err(|_| Trouble::Silent)?;
    Ok(server)
}

/// What its agents do.
pub fn read(s: &Server, days: i64) -> std::result::Result<Vec<Row>, Trouble> {
    let mut session: Session = secrets::load(&name(&s.id)).and_then(|t| Session::from_text(&t)).ok_or(Trouble::Ended)?;
    let key = Key::from_hex(&session.key).map_err(|_| Trouble::Ended)?;
    let renew = |session: &mut Session| {
        *session = trade(&key, &s.address, &renewal(&session.token)).map_err(why)?;
        keep(&s.id, session).map_err(|_| Trouble::Silent)
    };
    let mut fresh = false;
    if session.until - util::now() < 300 {
        renew(&mut session)?;
        fresh = true;
    }
    let url = format!("{}{THREADS}", s.address);
    let ask = |session: &Session| web::call(&format!("{url}{THREADS_QUERY}"), &format!("{}\r\n{PROTOCOL}", proven(&key, "GET", &url, Some(&session.token))?), None);
    let mut answer = ask(&session);
    // The clocks may differ about when the token ran out.
    if !fresh && answer.as_ref().is_err_and(web::refused) {
        renew(&mut session)?;
        answer = ask(&session);
    }
    threads(&answer.map_err(why)?, util::now(), days).ok_or(Trouble::Silent)
}
