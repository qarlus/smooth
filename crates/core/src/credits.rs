//! What is left on accounts that are paid in advance, as their services answer it.
use crate::date::DAY;
use crate::usage::{moment, num, Plan, Window};
use serde_json::Value;

/// A service that tells how much is left to whoever has a key.
#[derive(Debug)]
pub struct Service {
    pub id: &'static str,
    pub name: &'static str,
    pub url: &'static str,
    /// The header the key goes into, up to the key itself. Empty when `gh` does the asking.
    pub header: &'static str,
    /// Where programs commonly keep the key.
    pub vars: &'static [&'static str],
    /// What Pi and OpenCode call the service in their `auth.json`.
    pub other: &'static [&'static str],
    read: fn(&Value) -> Option<Vec<Window>>,
}

const BEARER: &str = "Authorization: Bearer ";
const fn service(id: &'static str, name: &'static str, url: &'static str, vars: &'static [&'static str], read: fn(&Value) -> Option<Vec<Window>>) -> Service {
    Service { id, name, url, header: BEARER, vars, other: &[], read }
}

pub const SERVICES: &[Service] = &[
    Service { other: &["openrouter"], ..service("openrouter", "OpenRouter", "https://openrouter.ai/api/v1/credits", &["OPENROUTER_API_KEY"], openrouter) },
    Service { other: &["opencode-go"], ..service("opencode-go", "OpenCode Go", "https://opencode.ai/zen/go/v1/usage", &[], opencode) },
    Service { other: &["zai", "zai-coding-plan"], ..service("zai", "Z.ai", "https://api.z.ai/api/monitor/usage/quota/limit", &["ZAI_API_KEY", "Z_AI_API_KEY"], zai) },
    Service { header: "", ..service("copilot", "GitHub Copilot", "copilot_internal/user", &[], copilot) },
    Service { other: &["deepseek"], ..service("deepseek", "DeepSeek", "https://api.deepseek.com/user/balance", &["DEEPSEEK_API_KEY"], deepseek) },
    Service { other: &["kimi-coding", "kimi-for-coding"], ..service("kimi", "Kimi Code", "https://api.kimi.com/coding/v1/usages", &["KIMI_API_KEY"], kimi) },
    Service { other: &["moonshotai"], ..service("moonshot", "Moonshot", "https://api.moonshot.ai/v1/users/me/balance", &["MOONSHOT_API_KEY"], moonshot) },
    Service { other: &["vercel-ai-gateway", "vercel"], ..service("vercel", "Vercel AI Gateway", "https://ai-gateway.vercel.sh/v1/credits", &["AI_GATEWAY_API_KEY"], vercel) },
    Service { other: &["synthetic"], ..service("synthetic", "Synthetic", "https://api.synthetic.new/v2/quotas", &["SYNTHETIC_API_KEY"], synthetic) },
    Service { other: &["poe"], ..service("poe", "Poe", "https://api.poe.com/usage/current_balance", &["POE_API_KEY"], poe) },
    Service { other: &["venice"], ..service("venice", "Venice", "https://api.venice.ai/api/v1/billing/balance", &["VENICE_API_KEY"], venice) },
    Service { other: &["novita-ai"], ..service("novita", "Novita", "https://api.novita.ai/openapi/v1/billing/balance/detail", &["NOVITA_API_KEY"], novita) },
    Service { other: &["deepinfra"], ..service("deepinfra", "DeepInfra", "https://api.deepinfra.com/payment/checklist?compute_owed=true", &["DEEPINFRA_API_KEY"], deepinfra) },
    Service { header: "xi-api-key: ", ..service("elevenlabs", "ElevenLabs", "https://api.elevenlabs.io/v1/user/subscription", &["ELEVENLABS_API_KEY", "XI_API_KEY"], elevenlabs) },
    service("firecrawl", "Firecrawl", "https://api.firecrawl.dev/v2/team/credit-usage", &["FIRECRAWL_API_KEY"], firecrawl),
    service("tavily", "Tavily", "https://api.tavily.com/usage", &["TAVILY_API_KEY"], tavily),
    service("stability", "Stability AI", "https://api.stability.ai/v1/user/balance", &["STABILITY_API_KEY"], stability),
];

pub fn find(id: &str) -> Option<&'static Service> {
    SERVICES.iter().find(|s| s.id == id)
}

/// Something that can be sent as a key. Settings of other programs may hold a command or a name of a variable instead.
pub fn key(s: &str) -> Option<&str> {
    let s = s.trim();
    (s.len() >= 8 && s.bytes().all(|b| b.is_ascii_graphic()) && !s.starts_with(['$', '!', '{'])).then_some(s)
}

impl Service {
    /// The account as of `seen`, or nothing when the answer is not what it should be.
    pub fn plan(&self, json: &str, seen: i64) -> Option<Plan> {
        let v: Value = serde_json::from_str(json).ok()?;
        let windows = (self.read)(&v).filter(|w| !w.is_empty())?;
        Some(Plan { id: format!("credit:{}", self.id), name: self.name.into(), maker: self.name.into(), windows, seen, spare: 0 })
    }
    /// The key in the `auth.json` of Pi or OpenCode: `{"openrouter": {"type": …, "key": "…"}}`.
    pub fn key_in(&self, auth: &str) -> Option<String> {
        let v: Value = serde_json::from_str(auth).ok()?;
        self.other.iter().find_map(|k| Some(key(v.get(k)?.get("key")?.as_str()?)?.to_string()))
    }
}

/// `1234567.8` as `1,234,568`.
fn grouped(n: f64) -> String {
    let s = format!("{:.0}", n.abs());
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}
/// An amount of money. Nobody knows what it once was, so there is no share of it, only too little.
fn money(n: f64, sign: &str) -> Window {
    let whole = if n.abs() >= 1000.0 { grouped(n) } else { format!("{:.2}", n.abs()) };
    let used = match n {
        n if n <= 0.0 => 100.0,
        n if n < 1.0 => 95.0,
        _ => 0.0,
    };
    Window { used, left: Some(format!("{}{sign}{whole}", if n < 0.0 { "-" } else { "" })), money: Some(n), ..Default::default() }
}
/// So many credits, of which there were `of` at the start, if that is known.
fn count(left: f64, of: f64) -> Window {
    let used = match left {
        l if l <= 0.0 => 100.0,
        l if of > 0.0 => (100.0 - l / of * 100.0).clamp(0.0, 100.0) as f32,
        _ => 0.0,
    };
    Window { used, left: Some(grouped(left.max(0.0))), ..Default::default() }
}
fn share(label: &str, used: f64, resets_at: i64, length: i64) -> Window {
    Window { label: label.into(), used: used.clamp(0.0, 100.0) as f32, resets_at, length, left: None, money: None }
}
fn at(v: &Value, k: &str) -> i64 {
    v.get(k).and_then(moment).unwrap_or(0)
}

fn openrouter(v: &Value) -> Option<Vec<Window>> {
    let d = v.get("data")?;
    Some(vec![money(num(d, &["total_credits"])? - num(d, &["total_usage"])?, "$")])
}
fn deepseek(v: &Value) -> Option<Vec<Window>> {
    let one = |b: &Value| {
        let sign = if b.get("currency").and_then(Value::as_str) == Some("CNY") { "¥" } else { "$" };
        Some(money(num(b, &["total_balance"])?, sign))
    };
    let mut all: Vec<_> = v.get("balance_infos")?.as_array()?.iter().filter_map(one).collect();
    // An empty purse in another currency says nothing.
    if all.iter().any(|w| w.used < 100.0) {
        all.retain(|w| w.used < 100.0);
    }
    Some(all)
}
fn moonshot(v: &Value) -> Option<Vec<Window>> {
    Some(vec![money(num(v.get("data")?, &["available_balance"])?, "$")])
}
fn vercel(v: &Value) -> Option<Vec<Window>> {
    let mut all = vec![money(num(v, &["balance"])?, "$")];
    if let Some((p, left)) = v.get("token_pass").and_then(|p| Some((p, num(p, &["remaining"])?))) {
        all.push(Window { label: "Token Pass".into(), resets_at: at(p, "resets_at"), ..money(left, "$") });
    }
    Some(all)
}
fn poe(v: &Value) -> Option<Vec<Window>> {
    Some(vec![count(num(v, &["current_point_balance"])?, 0.0)])
}
fn stability(v: &Value) -> Option<Vec<Window>> {
    Some(vec![count(num(v, &["credits"])?, 0.0)])
}
fn novita(v: &Value) -> Option<Vec<Window>> {
    Some(vec![money(num(v, &["availableBalance"])? / 10_000.0, "$")])
}
fn venice(v: &Value) -> Option<Vec<Window>> {
    let b = v.get("balances")?;
    let mut all = vec![];
    if let Some(d) = num(b, &["diem"]) {
        let of = num(v, &["diemEpochAllocation"]).unwrap_or(0.0);
        all.push(Window { label: "DIEM".into(), left: Some(format!("{d:.2}")), ..count(d, of) });
    }
    if let Some(d) = num(b, &["usd"]) {
        all.push(money(d, "$"));
    }
    Some(all)
}
/// What is owed is above zero there, what was paid in advance below.
fn deepinfra(v: &Value) -> Option<Vec<Window>> {
    Some(vec![money(-(num(v, &["stripe_balance"])? + num(v, &["recent"]).unwrap_or(0.0).max(0.0)), "$")])
}
fn elevenlabs(v: &Value) -> Option<Vec<Window>> {
    let of = num(v, &["character_limit"])?;
    Some(vec![Window { resets_at: at(v, "next_character_count_reset_unix"), ..count(of - num(v, &["character_count"])?, of) }])
}
fn firecrawl(v: &Value) -> Option<Vec<Window>> {
    let d = v.get("data")?;
    let left = num(d, &["remainingCredits"])?;
    Some(vec![Window { resets_at: at(d, "billingPeriodEnd"), ..count(left, num(d, &["planCredits"]).unwrap_or(0.0)) }])
}
fn tavily(v: &Value) -> Option<Vec<Window>> {
    let of = |v: &Value, used: &str, limit: &str| Some((num(v, &[used])?, num(v, &[limit])?));
    let (used, limit) = v.get("account").and_then(|a| of(a, "plan_usage", "plan_limit")).or_else(|| of(v.get("key")?, "usage", "limit"))?;
    Some(vec![count(limit - used, limit)])
}
fn opencode(v: &Value) -> Option<Vec<Window>> {
    let u = v.get("usage")?;
    let one = |(k, length): (&str, i64)| {
        let w = u.get(k)?;
        Some(share("", num(w, &["percent"])?, at(w, "resetsAt"), length))
    };
    Some([("rolling", 5 * 3600), ("weekly", 7 * DAY), ("monthly", 30 * DAY)].into_iter().filter_map(one).collect())
}
fn zai(v: &Value) -> Option<Vec<Window>> {
    let one = |l: &Value| {
        // Days, hours, minutes, weeks.
        let unit = match num(l, &["unit"]).unwrap_or(0.0) as i64 {
            1 => DAY,
            3 => 3600,
            5 => 60,
            6 => 7 * DAY,
            _ => 0,
        };
        let length = unit * num(l, &["number"]).unwrap_or(0.0).clamp(0.0, 1000.0) as i64;
        match l.get("type")?.as_str()? {
            "TOKENS_LIMIT" | "CREDIT_LIMIT" => Some(share("", num(l, &["percentage"])?, at(l, "nextResetTime"), length)),
            "TIME_LIMIT" => Some(share("MCP", num(l, &["percentage"])?, at(l, "nextResetTime"), 0)),
            _ => None,
        }
    };
    Some(v.get("data")?.get("limits")?.as_array()?.iter().filter_map(one).collect())
}
fn kimi(v: &Value) -> Option<Vec<Window>> {
    // The newer answer has shares by name, the older one counts.
    if let Some(p) = v.get("usages").filter(|p| p.is_object()) {
        let one = |(k, length): (&str, i64)| {
            let w = p.get(k)?;
            Some(share("", num(w, &["used_ratio"])? * 100.0, at(w, "reset_time"), length))
        };
        let all: Vec<_> = [("limit_5h", 5 * 3600), ("limit_7d", 7 * DAY), ("limit_month_total", 30 * DAY)].into_iter().filter_map(one).collect();
        if !all.is_empty() {
            return Some(all);
        }
    }
    let one = |d: &Value, length| {
        let of = num(d, &["limit"]).filter(|l| *l > 0.0)?;
        let used = num(d, &["used"]).or_else(|| Some(of - num(d, &["remaining"])?))?;
        Some(share("", used / of * 100.0, d.get("resetTime").or(d.get("resetAt")).and_then(moment).unwrap_or(0), length))
    };
    let mut all = vec![];
    for l in v.get("limits").and_then(Value::as_array).into_iter().flatten() {
        let w = l.get("window").unwrap_or(&Value::Null);
        let unit = match w.get("timeUnit").and_then(Value::as_str).unwrap_or_default() {
            u if u.ends_with("DAY") => DAY,
            u if u.ends_with("HOUR") => 3600,
            _ => 60,
        };
        all.extend(l.get("detail").and_then(|d| one(d, num(w, &["duration"]).unwrap_or(0.0).clamp(0.0, 1e5) as i64 * unit)));
    }
    all.extend(v.get("usage").and_then(|u| one(u, 7 * DAY)));
    Some(all)
}
fn synthetic(v: &Value) -> Option<Vec<Window>> {
    let mut all = vec![];
    // It fills up little by little, so there is no moment at which it starts over.
    if let Some((left, of)) = v.get("rollingFiveHourLimit").and_then(|w| Some((num(w, &["remaining"])?, num(w, &["max", "limit"])?))).filter(|w| w.1 > 0.0) {
        all.push(Window { length: 5 * 3600, left: None, ..count(left, of) });
    }
    if let Some(left) = v.get("weeklyTokenLimit").and_then(|w| num(w, &["percentRemaining"])) {
        all.push(share("", 100.0 - left, 0, 7 * DAY));
    }
    if let Some((s, used, of)) = v.get("subscription").and_then(|s| Some((s, num(s, &["requests"])?, num(s, &["limit"])?))).filter(|s| s.2 > 0.0 && all.is_empty()) {
        all.push(share("", used / of * 100.0, at(s, "renewsAt"), 0));
    }
    Some(all)
}
/// What `gh api copilot_internal/user` says.
fn copilot(v: &Value) -> Option<Vec<Window>> {
    let resets_at = v.get("quota_reset_date_utc").or(v.get("quota_reset_date")).and_then(moment).unwrap_or(0);
    let q = v.get("quota_snapshots")?;
    let one = |(k, label): (&str, &str)| {
        let w = q.get(k)?;
        let is = |k: &str| w.get(k).and_then(Value::as_bool);
        if is("unlimited") == Some(true) || is("has_quota") == Some(false) {
            return None;
        }
        Some(share(label, 100.0 - num(w, &["percent_remaining"])?, resets_at, 30 * DAY))
    };
    Some([("premium_interactions", "Premium"), ("chat", "Chat"), ("completions", "Completions")].into_iter().filter_map(one).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn read(id: &str, json: &str) -> Vec<Window> {
        find(id).unwrap().plan(json, 7).unwrap_or_else(|| panic!("{id}")).windows
    }
    fn left(id: &str, json: &str) -> (String, f32) {
        let w = &read(id, json)[0];
        (w.left.clone().unwrap(), w.used)
    }
    #[test]
    fn reads_balances() {
        let is = |s: &str, used| (s.to_string(), used);
        assert_eq!(left("openrouter", r#"{"data":{"total_credits":100.5,"total_usage":25.75}}"#), is("$74.75", 0.0));
        assert_eq!(left("openrouter", r#"{"data":{"total_credits":10,"total_usage":9.5}}"#), is("$0.50", 95.0));
        assert_eq!(left("deepseek", r#"{"is_available":true,"balance_infos":[{"currency":"USD","total_balance":"0.00"},{"currency":"CNY","total_balance":"110.00"}]}"#), is("¥110.00", 0.0));
        assert_eq!(left("moonshot", r#"{"code":0,"data":{"available_balance":-2.5,"voucher_balance":0}}"#), is("-$2.50", 100.0));
        assert_eq!(left("vercel", r#"{"balance":"95.50","token_pass":null,"total_used":"4.50"}"#), is("$95.50", 0.0));
        assert_eq!(left("poe", r#"{"current_point_balance":1234567}"#), is("1,234,567", 0.0));
        assert_eq!(left("stability", r#"{"credits":0.6336}"#).1, 0.0);
        assert_eq!(left("novita", r#"{"availableBalance":"1000000","cashBalance":"800000"}"#), is("$100.00", 0.0));
        assert_eq!(left("deepinfra", r#"{"stripe_balance":-12.0,"recent":2.0}"#), is("$10.00", 0.0));
        assert_eq!(left("venice", r#"{"balances":{"diem":25,"usd":3},"diemEpochAllocation":100}"#), is("25.00", 75.0));
        assert_eq!(left("elevenlabs", r#"{"character_count":1000,"character_limit":10000,"next_character_count_reset_unix":1738356858}"#), is("9,000", 10.0));
        assert_eq!(left("firecrawl", r#"{"success":true,"data":{"remainingCredits":1000,"planCredits":500,"billingPeriodEnd":null}}"#), is("1,000", 0.0), "bought more than the plan has");
        assert_eq!(left("tavily", r#"{"key":{"usage":1,"limit":null},"account":{"plan_usage":250,"plan_limit":1000}}"#), is("750", 25.0));
    }
    #[test]
    fn reads_quotas() {
        let all = |id: &str, json: &str| read(id, json).into_iter().map(|w| (w.label, w.used, w.length)).collect::<Vec<_>>();
        let w = |l: &str, used, length| (l.to_string(), used, length);
        assert_eq!(all("opencode-go", r#"{"usage":{"rolling":{"percent":6,"resetsAt":"2099-08-14T21:01:47.112Z"},"weekly":{"percent":100}}}"#), [w("", 6.0, 18000), w("", 100.0, 7 * DAY)]);
        assert_eq!(
            all(
                "zai",
                r#"{"data":{"limits":[{"type":"TOKENS_LIMIT","unit":3,"number":5,"percentage":12,"nextResetTime":1700000000000},{"type":"TIME_LIMIT","unit":5,"number":1,"percentage":3},{"type":"NEW"}]}}"#
            ),
            [w("", 12.0, 18000), w("MCP", 3.0, 0)]
        );
        assert_eq!(
            all("kimi", r#"{"usage":{"limit":"100","remaining":"75"},"limits":[{"window":{"duration":300,"timeUnit":"TIME_UNIT_MINUTE"},"detail":{"limit":"50","used":"5"}}]}"#),
            [w("", 10.0, 18000), w("", 25.0, 7 * DAY)]
        );
        assert_eq!(all("kimi", r#"{"usages":{"limit_5h":{"used_ratio":0.5}}}"#), [w("", 50.0, 18000)]);
        assert_eq!(all("synthetic", r#"{"subscription":{"limit":200,"requests":50}}"#), [w("", 25.0, 0)]);
        assert_eq!(
            all(
                "copilot",
                r#"{"quota_reset_date":"2027-01-01","quota_snapshots":{"chat":{"has_quota":true,"percent_remaining":90},"completions":{"unlimited":true},"premium_interactions":{"has_quota":false,"percent_remaining":0}}}"#
            ),
            [w("Chat", 10.0, 30 * DAY)]
        );
    }
    #[test]
    fn an_error_is_no_balance() {
        for s in SERVICES {
            for bad in ["", "null", "[]", "{}", r#"{"error":{"code":401}}"#, r#"{"data":null}"#, r#"{"data":[],"usage":7,"balances":0}"#] {
                assert_eq!(s.plan(bad, 0), None, "{} {bad}", s.id);
            }
            assert!(s.header.is_empty() || s.url.starts_with("https://"), "{}", s.id);
            assert_eq!(SERVICES.iter().filter(|o| o.id == s.id).count(), 1);
        }
    }
    #[test]
    fn finds_keys_of_other_programs() {
        let s = find("openrouter").unwrap();
        assert_eq!(s.key_in(r#"{"openrouter":{"type":"api_key","key":"sk-or-12345"}}"#).as_deref(), Some("sk-or-12345"));
        for no in [r#"{"openrouter":{"key":"!security find"}}"#, r#"{"openrouter":{"key":"$OPENROUTER"}}"#, r#"{"openrouter":{"key":"sk-or\r\nX: y"}}"#, "{}", "x"] {
            assert_eq!(s.key_in(no), None, "{no}");
        }
    }
}
