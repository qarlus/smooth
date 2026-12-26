//! T3 Code on other computers. A pairing link of theirs is exchanged once for a session that may read the list of threads and
//! nothing else. The session belongs to a key made here, and every request proves that with a signature (RFC 9449).
use crate::agents::Row;
use crate::date::DAY;
use crate::usage::moment;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// All that is asked for, whatever the link would allow.
const SCOPE: &str = "orchestration:read";
/// Goes with every request for threads. Another version is not understood here.
pub const PROTOCOL: &str = "x-t3-orchestration-protocol: 2";
pub const ABOUT: &str = ".well-known/t3/environment";
pub const TOKEN: &str = "oauth/token";
/// Without threads that were put away long ago, and without helpers that have nothing to do.
pub const THREADS: &str = "api/orchestration/shell";
pub const THREADS_QUERY: &str = "?omitIdleSubagents=1&omitOlderSettled=1";

/// A server the user has connected. The session itself is kept by Windows.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Server {
    pub id: String,
    pub name: String,
    /// With a slash at the end.
    pub address: String,
}

/// Kept in the Credential Manager.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Session {
    /// The private key, in hexadecimal.
    pub key: String,
    pub token: String,
    /// When the token runs out. The session goes on for a month after its last renewal.
    pub until: i64,
}
impl Session {
    pub fn text(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }
    pub fn from_text(s: &str) -> Option<Session> {
        serde_json::from_str(s).ok()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pairing {
    pub address: String,
    pub code: String,
}

fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let (mut out, mut i) = (vec![], 0);
    while i < b.len() {
        let hex = |i: usize| b.get(i).and_then(|c| (*c as char).to_digit(16));
        match (b[i], hex(i + 1), hex(i + 2)) {
            (b'%', Some(h), Some(l)) => {
                out.push((h * 16 + l) as u8);
                i += 2;
            }
            (b'+', ..) => out.push(b' '),
            (c, ..) => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}
fn param(query: &str, name: &str) -> Option<String> {
    query.split('&').filter_map(|p| p.split_once('=')).find(|(k, _)| *k == name).map(|(_, v)| decode(v).trim().to_string()).filter(|v| !v.is_empty())
}

/// Whether an address is one of a home or office network, where servers often have no certificate.
fn nearby(host: &str) -> bool {
    let n: Vec<u8> = host.split('.').filter_map(|p| p.parse().ok()).collect();
    match n[..] {
        [10 | 127, _, _, _] | [192, 168, _, _] => host.split('.').count() == 4,
        [172, b, _, _] => (16..32).contains(&b),
        // Tailscale, which encrypts by itself.
        [100, b, _, _] => (64..128).contains(&b),
        _ => host == "localhost" || host.ends_with(".local") || host.ends_with(".ts.net") || !host.contains('.') && !host.is_empty(),
    }
}
/// The address of a server in its one true form, which is also the one that gets signed.
fn address(s: &str) -> Option<String> {
    let (scheme, rest) = s.split_once("://").unwrap_or(("https", s));
    let host = rest.split(['/', '?', '#']).next()?.to_lowercase();
    let scheme = scheme.to_lowercase();
    let (name, port) = host.rsplit_once(':').unwrap_or((&host, ""));
    let plain = name.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b)) && port.bytes().all(|b| b.is_ascii_digit());
    if name.is_empty() || !plain {
        return None;
    }
    let usual = match scheme.as_str() {
        "https" => "443",
        "http" if nearby(name) => "80",
        _ => return None,
    };
    Some(if port.is_empty() || port == usual { format!("{scheme}://{name}/") } else { format!("{scheme}://{name}:{port}/") })
}
/// What T3 Code shows as a link for pairing: `https://server/pair#token=…`, the same wrapped in `t3code://pair`, or one of the
/// hosted app that names the server as `host`.
pub fn pairing(link: &str) -> Option<Pairing> {
    let link = link.trim();
    if link.get(..6)?.eq_ignore_ascii_case("t3code") {
        let (head, query) = link.split_once('?')?;
        let inner = param(query, "pairingUrl")?;
        // Not one in another one in another one.
        return (head.trim_end_matches('/').ends_with("://pair") && !inner.starts_with("t3code")).then(|| pairing(&inner))?;
    }
    let (front, hash) = link.split_once('#').unwrap_or((link, ""));
    let query = front.split_once('?').map_or("", |q| q.1);
    let code = param(hash, "token").or_else(|| param(query, "token"))?;
    let address = address(&param(query, "host").unwrap_or_else(|| front.to_string()))?;
    Some(Pairing { address, code })
}

pub fn base64url(b: &[u8]) -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for c in b.chunks(3) {
        let n = c.iter().fold(0u32, |n, b| n << 8 | *b as u32) << (8 * (3 - c.len()));
        (0..=c.len()).for_each(|i| out.push(LETTERS[(n >> (18 - 6 * i)) as usize & 63] as char));
    }
    out
}
/// What is to be signed for one request. `public`: both halves of the key. `token`: the hash of the token that goes along.
pub fn proof(method: &str, url: &str, public: &[u8; 64], once: &str, now: i64, token: Option<&[u8]>) -> String {
    let head = json!({ "typ": "dpop+jwt", "alg": "ES256", "jwk": { "kty": "EC", "crv": "P-256", "x": base64url(&public[..32]), "y": base64url(&public[32..]) } });
    let mut body = json!({ "htm": method, "htu": url, "jti": once, "iat": now });
    if let Some(t) = token {
        body["ath"] = base64url(t).into();
    }
    format!("{}.{}", base64url(head.to_string().as_bytes()), base64url(body.to_string().as_bytes()))
}

fn exchange(kind: &str, token: &str, more: &str) -> String {
    let e = crate::search::encode;
    let grant = e("urn:ietf:params:oauth:grant-type:token-exchange");
    let access = "urn:ietf:params:oauth:token-type:access_token";
    format!("grant_type={grant}&subject_token={}&subject_token_type={}&requested_token_type={}{more}", e(token), e(kind), e(access))
}
/// Trade the code of a link for a session.
pub fn first(code: &str) -> String {
    let more = format!("&scope={}&client_label={}&client_device_type=desktop&client_os=Windows", crate::search::encode(SCOPE), crate::APP);
    exchange("urn:t3:params:oauth:token-type:environment-bootstrap", code, &more)
}
pub fn renewal(token: &str) -> String {
    exchange("urn:ietf:params:oauth:token-type:access_token", token, "")
}
/// The token of an answer, and when it runs out. A session that could do more than read is not taken.
pub fn token(answer: &str, now: i64) -> Option<(String, i64)> {
    let v: Value = serde_json::from_str(answer).ok()?;
    let t = v["access_token"].as_str().filter(|t| !t.is_empty() && t.bytes().all(|b| b.is_ascii_graphic()))?;
    (v["token_type"] == "DPoP" && v["scope"] == SCOPE).then(|| (t.to_string(), now + v["expires_in"].as_i64().unwrap_or(0)))
}
/// Who the server is.
pub fn about(answer: &str, address: &str) -> Option<Server> {
    let v: Value = serde_json::from_str(answer).ok()?;
    let text = |k: &str| v[k].as_str().map(str::trim).filter(|s| !s.is_empty()).map(String::from);
    Some(Server { id: text("environmentId")?, name: text("label")?, address: address.into() })
}

/// The threads that moved in the last `days`, the way the database of this computer has them.
pub fn threads(answer: &str, now: i64, days: i64) -> Option<Vec<Row>> {
    let v: Value = serde_json::from_str(answer).ok()?;
    let text = |v: &Value, k: &str| v[k].as_str().unwrap_or_default().to_string();
    let projects: Vec<_> = v["projects"].as_array()?.iter().map(|p| (text(p, "id"), text(p, "title"))).collect();
    let row = |t: &Value| {
        let moved = moment(&t["updatedAt"])?;
        let gone = ["archivedAt", "deletedAt"].iter().any(|k| !t[*k].is_null());
        let from = &t["lineage"];
        let run = text(t, "activityRunStatus");
        let status = if run.is_empty() { text(t, "status") } else { run };
        (!gone && moved > now - days * DAY).then(|| Row {
            id: text(t, "id"),
            title: text(t, "title"),
            project: projects.iter().find(|p| p.0 == text(t, "projectId")).map_or(String::new(), |p| p.1.clone()),
            parent: if from["relationshipToParent"] == "subagent" { text(from, "parentThreadId") } else { String::new() },
            run: text(t, "latestRunId"),
            queued: status == "queued",
            // One that waits for its turn is as good as at work.
            status: if status == "queued" { "waiting".into() } else { status },
            request: text(&t["pendingRuntimeRequest"], "kind"),
            background: t["pendingBackgroundTasks"].to_string(),
            moved,
        })
    };
    let mut rows: Vec<Row> = v["threads"].as_array()?.iter().filter_map(row).collect();
    rows.sort_by_key(|r| -r.moved);
    Some(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn links_for_pairing() {
        let p = |s: &str| pairing(s).map(|p| (p.address, p.code));
        let is = |a: &str, c: &str| Some((a.to_string(), c.to_string()));
        assert_eq!(p(" https://Box.example.com/pair#token=ABC234 "), is("https://box.example.com/", "ABC234"));
        assert_eq!(p("https://box.example.com:443/pair?token=ABC"), is("https://box.example.com/", "ABC"));
        assert_eq!(p("http://100.90.1.2:3773/pair#token=A%2BB"), is("http://100.90.1.2:3773/", "A+B"));
        assert_eq!(p("https://app.t3.codes/pair?host=https%3A%2F%2Fbox.example.com%3A8443&label=Box#token=ABC"), is("https://box.example.com:8443/", "ABC"));
        assert_eq!(p("t3code://pair?pairingUrl=https%3A%2F%2Fbox.example.com%2Fpair%23token%3DABC"), is("https://box.example.com/", "ABC"));
        assert_eq!(p("t3code-dev://pair/?pairingUrl=http%3A%2F%2Fbox%3A3773%2F%23token%3DABC"), is("http://box:3773/", "ABC"));
        for bad in [
            "",
            "abc",
            "żółć",
            "https://box.example.com/pair",
            "https://box.example.com/pair#token=",
            "http://box.example.com/pair#token=ABC",
            "http://100.200.1.2/#token=ABC",
            "ftp://box/#token=ABC",
            "https://user@box.example.com/#token=ABC",
            "https:///pair#token=ABC",
            "t3code://threads/a/b",
            "t3code://pair?pairingUrl=t3code%3A%2F%2Fpair",
        ] {
            assert_eq!(p(bad), None, "{bad}");
        }
    }
    #[test]
    fn letters_of_a_signature() {
        for (a, b) in [("", ""), ("f", "Zg"), ("fo", "Zm8"), ("foo", "Zm9v"), ("foob", "Zm9vYg")] {
            assert_eq!(base64url(a.as_bytes()), b);
        }
        assert_eq!(base64url(&[0xfb, 0xff]), "-_8");
        let p = proof("GET", "https://box/api", &[7; 64], "once", 100, Some(b"x"));
        assert_eq!(p.split('.').count(), 2);
        assert!(!p.contains('='));
    }
    #[test]
    fn a_session_that_only_reads() {
        let t = |scope: &str, kind: &str| token(&json!({ "access_token": "a.b", "token_type": kind, "expires_in": 3600, "scope": scope }).to_string(), 100);
        assert_eq!(t(SCOPE, "DPoP"), Some(("a.b".into(), 3700)));
        assert_eq!(t("orchestration:read terminal:operate", "DPoP"), None);
        assert_eq!(t(SCOPE, "Bearer"), None);
        let s = Session { key: "00".into(), token: "a.b".into(), until: 5 };
        assert_eq!((Session::from_text(&s.text()), Session::from_text("x")), (Some(s), None));
        assert!(first("A B").contains("subject_token=A%20B&") && first("x").contains("&scope=orchestration%3Aread&"));
        assert!(!renewal("x").contains("scope"));
        assert_eq!(about(r#"{"environmentId": "e", "label": " Box "}"#, "https://box/"), Some(Server { id: "e".into(), name: "Box".into(), address: "https://box/".into() }));
        assert_eq!(about("{}", ""), None);
    }
    #[test]
    fn threads_of_a_server() {
        let now = moment(&"2026-12-26T12:00:00Z".into()).unwrap();
        let t = |id: &str, more: Value| {
            let mut v = json!({ "id": id, "projectId": "p", "title": id, "status": "running", "updatedAt": "2026-12-26T10:00:00.000Z", "latestRunId": "r", "activityRunStatus": null,
                "archivedAt": null, "deletedAt": null, "pendingRuntimeRequest": null, "pendingBackgroundTasks": [], "lineage": { "parentThreadId": null, "relationshipToParent": null } });
            more.as_object().unwrap().iter().for_each(|(k, x)| v[k] = x.clone());
            v
        };
        let all = [
            t("a", json!({})),
            t("old", json!({ "updatedAt": "2026-12-01T10:00:00.000Z" })),
            t("gone", json!({ "archivedAt": "2026-12-26T10:00:00.000Z" })),
            t("asks", json!({ "pendingRuntimeRequest": { "id": "q", "kind": "user_input" }, "updatedAt": "2026-12-26T11:00:00.000Z" })),
            t("helper", json!({ "lineage": { "parentThreadId": "a", "relationshipToParent": "subagent" } })),
            t("fork", json!({ "lineage": { "parentThreadId": "a", "relationshipToParent": "fork" }, "status": "completed", "activityRunStatus": "running" })),
            t("next", json!({ "status": "queued" })),
        ];
        let rows = threads(&json!({ "projects": [{ "id": "p", "title": "Shop" }], "threads": all }).to_string(), now, 2).unwrap();
        assert_eq!(rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["asks", "a", "helper", "fork", "next"]);
        assert_eq!((rows[0].request.as_str(), rows[0].project.as_str(), rows[2].parent.as_str(), rows[3].parent.as_str()), ("user_input", "Shop", "a", ""));
        use crate::agents::{agents, Phase::*};
        assert_eq!(agents(&rows, "e", "").iter().map(|a| a.phase).collect::<Vec<_>>(), [Question, Working, Working, Working]);
        assert_eq!(threads(r#"{"resumable": true}"#, now, 2), None);
    }
}
