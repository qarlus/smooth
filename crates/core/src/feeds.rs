//! Parsers for the few things that come from the network, and for Steam's own files.
use crate::date::Date;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Town {
    pub name: String,
    pub region: String,
    pub lat: f64,
    pub lon: f64,
}

/// Open-Meteo's geocoding answer: every town of that name, so the user can pick.
pub fn towns(json: &str) -> Vec<Town> {
    let v: Value = serde_json::from_str(json).unwrap_or_default();
    let s = |x: &Value, k: &str| x.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    v["results"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| {
            let region = [s(t, "admin1"), s(t, "country")].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(", ");
            Some(Town { name: s(t, "name"), region, lat: t["latitude"].as_f64()?, lon: t["longitude"].as_f64()? })
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sky {
    Clear,
    Partly,
    Cloudy,
    Fog,
    Rain,
    Snow,
    Storm,
}

pub fn sky(code: i64) -> Sky {
    match code {
        0 | 1 => Sky::Clear,
        2 => Sky::Partly,
        45 | 48 => Sky::Fog,
        51..=67 | 80..=82 => Sky::Rain,
        71..=77 | 85 | 86 => Sky::Snow,
        95.. => Sky::Storm,
        _ => Sky::Cloudy,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Weather {
    pub temp: f32,
    pub feels: f32,
    pub wind: f32,
    pub humidity: f32,
    pub sky: Sky,
    pub day: bool,
    /// Local hour, temperature, sky, chance of rain.
    pub hours: Vec<(u8, f32, Sky, f32)>,
    /// Date, low, high, sky.
    pub days: Vec<(Date, f32, f32, Sky)>,
}

pub fn weather(json: &str) -> Option<Weather> {
    let v: Value = serde_json::from_str(json).ok()?;
    let c = v.get("current")?;
    let f = |x: &Value| x.as_f64().unwrap_or(0.0) as f32;
    let now = c["time"].as_str()?;
    let h = &v["hourly"];
    let hours = h["time"]
        .as_array()?
        .iter()
        .enumerate()
        .filter(|(_, t)| t.as_str().is_some_and(|t| t >= now.get(..13).unwrap_or(now)))
        .take(24)
        .filter_map(|(i, t)| Some((t.as_str()?.get(11..13)?.parse().ok()?, f(&h["temperature_2m"][i]), sky(h["weather_code"][i].as_i64()?), f(&h["precipitation_probability"][i]))))
        .collect();
    let d = &v["daily"];
    let days = d["time"]
        .as_array()?
        .iter()
        .enumerate()
        .filter_map(|(i, t)| Some((Date::parse(t.as_str()?)?, f(&d["temperature_2m_min"][i]), f(&d["temperature_2m_max"][i]), sky(d["weather_code"][i].as_i64()?))))
        .collect();
    Some(Weather {
        temp: f(&c["temperature_2m"]),
        feels: f(&c["apparent_temperature"]),
        wind: f(&c["wind_speed_10m"]),
        humidity: f(&c["relative_humidity_2m"]),
        sky: sky(c["weather_code"].as_i64()?),
        day: c["is_day"].as_i64() != Some(0),
        hours,
        days,
    })
}

/// The public contributions calendar of a GitHub profile: `(date, level 0-4, count)`, oldest first.
pub fn contributions(html: &str) -> Vec<(Date, u8, u32)> {
    let attr = |tag: &str, k: &str| -> Option<String> {
        let s = tag.find(&format!("{k}=\""))? + k.len() + 2;
        Some(tag[s..].split('"').next()?.to_string())
    };
    let mut counts = std::collections::HashMap::new();
    for t in html.split("<tool-tip").skip(1) {
        let (Some(id), Some(text)) = (attr(t.split('>').next().unwrap_or(""), "for"), t.split('>').nth(1)) else { continue };
        let n = text.trim_start().split(' ').next().unwrap_or("").replace(',', "").parse::<u32>().unwrap_or(0);
        counts.insert(id, n);
    }
    let mut out: Vec<_> = html
        .split("<td")
        .skip(1)
        .filter_map(|t| {
            let tag = t.split('>').next()?;
            let date = Date::parse(&attr(tag, "data-date")?)?;
            let n = attr(tag, "id").and_then(|id| counts.get(&id).copied()).unwrap_or(0);
            Some((date, attr(tag, "data-level")?.parse().ok()?, n))
        })
        .collect();
    out.sort();
    out
}

/// What `gh` says about whoever is signed in there.
#[derive(Clone, Debug, PartialEq)]
pub struct Viewer {
    pub login: String,
    pub id: String,
    pub days: Vec<(Date, u8, u32)>,
    /// The days already have private work in them.
    pub whole: bool,
}
pub const VIEWER: &str = "query{viewer{login id contributionsCollection{restrictedContributionsCount commitContributionsByRepository(maxRepositories:100){repository{isPrivate}} contributionCalendar{weeks{contributionDays{date contributionCount contributionLevel}}}}}}";

pub fn viewer(json: &str) -> Option<Viewer> {
    let v: Value = serde_json::from_str(json).ok()?;
    let v = v.pointer("/data/viewer")?;
    let c = v.get("contributionsCollection")?;
    let level = |s: &str| ["NONE", "FIRST_QUARTILE", "SECOND_QUARTILE", "THIRD_QUARTILE", "FOURTH_QUARTILE"].iter().position(|l| *l == s).unwrap_or(0) as u8;
    let weeks = c.pointer("/contributionCalendar/weeks")?.as_array()?;
    let mut days: Vec<_> = weeks
        .iter()
        .filter_map(|w| w.get("contributionDays")?.as_array())
        .flatten()
        .filter_map(|d| Some((Date::parse(d.get("date")?.as_str()?)?, level(d.get("contributionLevel")?.as_str()?), d.get("contributionCount")?.as_u64()? as u32)))
        .collect();
    days.sort();
    // GitHub keeps silent about private work when the token may not know the user, though the same token can read the repositories.
    let private = c.get("commitContributionsByRepository").and_then(Value::as_array).into_iter().flatten().any(|r| r.pointer("/repository/isPrivate").and_then(Value::as_bool) == Some(true));
    let whole = private || c.get("restrictedContributionsCount").and_then(Value::as_u64).unwrap_or(0) > 0;
    Some(Viewer { login: v.get("login")?.as_str()?.into(), id: v.get("id")?.as_str()?.into(), days, whole })
}

/// Asks for commits of one author since a moment, in every private repository or, page by page, in one.
/// Like GitHub itself it counts what is on the main branch, and nothing in forks.
pub const COMMITS: &str = "query($id:ID!,$since:GitTimestamp!){viewer{repositories(first:100,isFork:false,privacy:PRIVATE,affiliations:[OWNER,COLLABORATOR,ORGANIZATION_MEMBER],ownerAffiliations:[OWNER,COLLABORATOR,ORGANIZATION_MEMBER],orderBy:{field:PUSHED_AT,direction:DESC}){nodes{id defaultBranchRef{target{...on Commit{history(first:100,author:{id:$id},since:$since){pageInfo{hasNextPage endCursor}nodes{authoredDate}}}}}}}}}";
pub const MORE_COMMITS: &str = "query($id:ID!,$since:GitTimestamp!,$repo:ID!,$after:String!){node(id:$repo){...on Repository{id defaultBranchRef{target{...on Commit{history(first:100,after:$after,author:{id:$id},since:$since){pageInfo{hasNextPage endCursor}nodes{authoredDate}}}}}}}}";

/// A repository, and the place in it to go on from.
pub type More = (String, String);

/// The moments of the commits in an answer, and where there are more.
pub fn commits(json: &str) -> Option<(Vec<i64>, Vec<More>)> {
    let v: Value = serde_json::from_str(json).ok()?;
    let one = v.pointer("/data/node").filter(|n| n.is_object()).map(std::slice::from_ref);
    let repos = one.or_else(|| v.pointer("/data/viewer/repositories/nodes")?.as_array().map(|a| &a[..]))?;
    let (mut at, mut more) = (vec![], vec![]);
    for r in repos {
        // One without a single commit has no branch.
        let Some(h) = r.pointer("/defaultBranchRef/target/history") else { continue };
        at.extend(h.get("nodes").and_then(Value::as_array).into_iter().flatten().filter_map(|c| crate::usage::moment(c.get("authoredDate")?)));
        if h.pointer("/pageInfo/hasNextPage").and_then(Value::as_bool) == Some(true) {
            more.push((r.get("id")?.as_str()?.into(), h.pointer("/pageInfo/endCursor")?.as_str()?.into()));
        }
    }
    Some((at, more))
}

/// Ask for everything the user has opened, the latest first, a page at a time. GitHub counts these like commits.
pub const PULLS: &str =
    "query($after:String){viewer{opened:pullRequests(first:100,after:$after,orderBy:{field:CREATED_AT,direction:DESC}){pageInfo{hasNextPage endCursor}nodes{createdAt repository{isPrivate isFork}}}}}";
pub const ISSUES: &str =
    "query($after:String){viewer{opened:issues(first:100,after:$after,orderBy:{field:CREATED_AT,direction:DESC}){pageInfo{hasNextPage endCursor}nodes{createdAt repository{isPrivate isFork}}}}}";

/// When something was opened in a private repository, not before `since`, and where to go on if there may be more.
pub fn opened(json: &str, since: i64) -> Option<(Vec<i64>, Option<String>)> {
    let v: Value = serde_json::from_str(json).ok()?;
    let v = v.pointer("/data/viewer/opened")?;
    let is = |n: &Value, k: &str| n.pointer(k).and_then(Value::as_bool) == Some(true);
    let all: Vec<_> = v.get("nodes")?.as_array()?.iter().filter_map(|n| Some((n, crate::usage::moment(n.get("createdAt")?)?))).collect();
    let more = is(v, "/pageInfo/hasNextPage") && all.last().is_some_and(|l| l.1 >= since);
    let next = v.pointer("/pageInfo/endCursor").and_then(Value::as_str).filter(|_| more).map(String::from);
    Some((all.into_iter().filter(|(n, t)| *t >= since && is(n, "/repository/isPrivate") && !is(n, "/repository/isFork")).map(|x| x.1).collect(), next))
}

/// Put more commits into a calendar. The shades are quarters of the best day, as on GitHub.
pub fn add_commits(days: &mut [(Date, u8, u32)], on: &[Date]) {
    if on.is_empty() {
        return;
    }
    for d in on {
        if let Ok(i) = days.binary_search_by_key(d, |x| x.0) {
            days[i].2 += 1;
        }
    }
    let best = days.iter().map(|d| d.2).max().unwrap_or(0).max(1);
    for d in days {
        d.1 = (d.2 * 4).div_ceil(best) as u8;
    }
}

/// `"key" "value"` pairs anywhere in a Valve KeyValues file.
pub fn vdf<'a>(text: &'a str, key: &str) -> Vec<&'a str> {
    text.lines()
        .filter_map(|l| {
            let mut q = l.split('"');
            q.next()?;
            let k = q.next()?;
            q.next()?;
            let v = q.next()?;
            k.eq_ignore_ascii_case(key).then_some(v)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn picks_a_london() {
        let t = towns(
            r#"{"results":[{"name":"London","admin1":"England","country":"United Kingdom","latitude":51.5,"longitude":-0.1},{"name":"London","admin1":"Ontario","country":"Canada","latitude":42.9,"longitude":-81.2}]}"#,
        );
        assert_eq!(t[1].region, "Ontario, Canada");
        assert!(towns("{}").is_empty() && towns("x").is_empty());
    }
    #[test]
    fn reads_weather() {
        let w = weather(
            r#"{"current":{"time":"2026-12-24T11:15","temperature_2m":5.1,"apparent_temperature":2.0,"wind_speed_10m":9,"relative_humidity_2m":80,"weather_code":61,"is_day":1},
          "hourly":{"time":["2026-12-24T10:00","2026-12-24T11:00","2026-12-24T12:00"],"temperature_2m":[4,5,6],"weather_code":[3,61,0],"precipitation_probability":[1,2,3]},
          "daily":{"time":["2026-12-24"],"temperature_2m_min":[1],"temperature_2m_max":[7],"weather_code":[95]}}"#,
        )
        .unwrap();
        assert_eq!((w.sky, w.hours.len(), w.hours[0].0, w.days[0].3), (Sky::Rain, 2, 11, Sky::Storm));
        assert!(weather("{}").is_none());
    }
    #[test]
    fn reads_contributions() {
        let h = r#"<td data-date="2026-12-24" id="d-0-1" data-level="3" role="x"></td><td data-date="2026-12-23" id="d-0-0" data-level="0"></td>
          <tool-tip id="t1" for="d-0-1" x>13 contributions on December 24th.</tool-tip><tool-tip for="d-0-0">No contributions on December 23rd.</tool-tip>"#;
        assert_eq!(contributions(h), [(Date::new(2026, 12, 23), 0, 0), (Date::new(2026, 12, 24), 3, 13)]);
    }
    #[test]
    fn private_commits_are_added_once() {
        let json = |private: bool| {
            format!(
                r#"{{"data":{{"viewer":{{"login":"ada","id":"U1","contributionsCollection":{{"restrictedContributionsCount":0,"commitContributionsByRepository":[{{"repository":{{"isPrivate":{private}}}}}],
                "contributionCalendar":{{"weeks":[{{"contributionDays":[{{"date":"2026-12-23","contributionCount":0,"contributionLevel":"NONE"}},{{"date":"2026-12-24","contributionCount":2,"contributionLevel":"FOURTH_QUARTILE"}}]}}]}}}}}}}}}}"#
            )
        };
        assert!(viewer(&json(true)).unwrap().whole && viewer("{}").is_none());
        let mut v = viewer(&json(false)).unwrap();
        assert_eq!((v.whole, v.login.as_str(), v.days[1]), (false, "ada", (Date::new(2026, 12, 24), 4, 2)));
        let (a, b) = (Date::new(2026, 12, 23), Date::new(2026, 12, 24));
        add_commits(&mut v.days, &[a, b, b, Date::new(2020, 1, 1)]);
        assert_eq!(v.days, [(a, 1, 1), (b, 4, 4)]);
    }
    #[test]
    fn reads_commits_and_where_there_are_more() {
        let h = |next: bool| {
            format!(r#"{{"id":"R1","defaultBranchRef":{{"target":{{"history":{{"pageInfo":{{"hasNextPage":{next},"endCursor":"c"}},"nodes":[{{"authoredDate":"1970-01-02T00:00:00Z"}}]}}}}}}}}"#)
        };
        let all = format!(r#"{{"data":{{"viewer":{{"repositories":{{"nodes":[{},{{"id":"R2","defaultBranchRef":null}}]}}}}}}}}"#, h(true));
        assert_eq!(commits(&all), Some((vec![86400], vec![("R1".into(), "c".into())])));
        assert_eq!(commits(&format!(r#"{{"data":{{"node":{}}}}}"#, h(false))), Some((vec![86400], vec![])));
        assert_eq!(commits(r#"{"data":null}"#), None);
    }
    #[test]
    fn what_was_opened_in_private() {
        let n = |at: &str, private: bool, fork: bool| format!(r#"{{"createdAt":"{at}T00:00:00Z","repository":{{"isPrivate":{private},"isFork":{fork}}}}}"#);
        let page = |nodes: &[String]| format!(r#"{{"data":{{"viewer":{{"opened":{{"pageInfo":{{"hasNextPage":true,"endCursor":"c"}},"nodes":[{}]}}}}}}}}"#, nodes.join(","));
        let new = [n("1970-01-04", true, false), n("1970-01-04", false, false), n("1970-01-03", true, true), n("1970-01-03", true, false)];
        assert_eq!(opened(&page(&new), 86400), Some((vec![3 * 86400, 2 * 86400], Some("c".into()))));
        // Everything after an old one is older still.
        assert_eq!(opened(&page(&[new[0].clone(), n("1970-01-01", true, false)]), 86400), Some((vec![3 * 86400], None)));
        assert_eq!(opened(r#"{"data":null}"#, 0), None);
    }
    #[test]
    fn reads_steam() {
        assert_eq!(vdf("\"AppState\"\n{\n\t\"appid\"\t\t\"322170\"\n\t\"name\"\t\t\"Geometry Dash\"\n}", "name"), ["Geometry Dash"]);
    }
}
