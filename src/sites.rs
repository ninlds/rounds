//! Which hostnames a site covers, and reading an address someone typed or pasted.
//! The companion lists come from Cage.

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Site {
    pub domain: String,
    pub on: bool,
}

/// Every hostname to block for the sites that are switched on.
pub fn hosts(sites: &[Site]) -> Vec<String> {
    let mut set = BTreeSet::new();
    for site in sites.iter().filter(|s| s.on) {
        let d = site.domain.trim().to_ascii_lowercase();
        if is_apex_like(&d) {
            set.insert(format!("www.{d}"));
        }
        set.extend(known_extras(&d));
        set.insert(d);
    }
    set.retain(|h| is_valid_hostname(h) && !is_protected_host(h));
    set.into_iter().collect()
}

fn is_two_level_public_suffix(domain: &str) -> bool {
    const SUFFIXES: &[&str] = &[
        ".co.uk", ".org.uk", ".ac.uk", ".gov.uk", ".com.au", ".net.au", ".org.au", ".co.jp",
        ".ne.jp", ".or.jp", ".com.br", ".org.br", ".net.br", ".co.nz", ".co.in", ".com.mx",
        ".com.ar", ".co.za", ".com.sg", ".com.tw", ".com.hk", ".co.kr",
    ];
    SUFFIXES.iter().any(|s| domain.ends_with(s))
}

fn is_apex_like(domain: &str) -> bool {
    let count = domain.split('.').count();
    count == 2 || (count == 3 && is_two_level_public_suffix(domain))
}

fn known_extras(domain: &str) -> Vec<String> {
    match domain {
        "reddit.com" => vec![
            "www.reddit.com".into(),
            "old.reddit.com".into(),
            "new.reddit.com".into(),
            "sh.reddit.com".into(),
            "amp.reddit.com".into(),
            "m.reddit.com".into(),
            "np.reddit.com".into(),
            "redd.it".into(),
            "i.redd.it".into(),
            "v.redd.it".into(),
        ],
        "youtube.com" | "youtu.be" => vec![
            "youtube.com".into(),
            "www.youtube.com".into(),
            "m.youtube.com".into(),
            "music.youtube.com".into(),
            "tv.youtube.com".into(),
            "youtube-nocookie.com".into(),
            "www.youtube-nocookie.com".into(),
            "youtu.be".into(),
        ],
        "x.com" | "twitter.com" => vec![
            "x.com".into(),
            "www.x.com".into(),
            "mobile.x.com".into(),
            "api.x.com".into(),
            "pro.x.com".into(),
            "tweetdeck.x.com".into(),
            "twitter.com".into(),
            "www.twitter.com".into(),
            "mobile.twitter.com".into(),
            "api.twitter.com".into(),
            "tweetdeck.twitter.com".into(),
            "syndication.twitter.com".into(),
            "abs.twimg.com".into(),
            "pbs.twimg.com".into(),
        ],
        "instagram.com" => vec!["www.instagram.com".into(), "m.instagram.com".into()],
        "tiktok.com" => vec!["www.tiktok.com".into(), "m.tiktok.com".into()],
        "twitch.tv" => vec![
            "www.twitch.tv".into(),
            "m.twitch.tv".into(),
            "clips.twitch.tv".into(),
        ],
        "linkedin.com" => vec!["www.linkedin.com".into(), "m.linkedin.com".into()],
        "facebook.com" | "fb.com" => vec![
            "facebook.com".into(),
            "www.facebook.com".into(),
            "m.facebook.com".into(),
            "mbasic.facebook.com".into(),
            "web.facebook.com".into(),
            "fb.com".into(),
            "www.fb.com".into(),
        ],
        "bsky.app" => vec!["www.bsky.app".into(), "bsky.social".into()],
        "threads.net" | "threads.com" => vec![
            "threads.net".into(),
            "www.threads.net".into(),
            "threads.com".into(),
            "www.threads.com".into(),
        ],
        "netflix.com" => vec!["www.netflix.com".into()],
        "discord.com" => vec![
            "www.discord.com".into(),
            "ptb.discord.com".into(),
            "canary.discord.com".into(),
        ],
        "pinterest.com" => vec!["www.pinterest.com".into()],
        "tumblr.com" => vec!["www.tumblr.com".into()],
        _ => vec![],
    }
}

/// `https://www.reddit.com/r/x` and `reddit.com` both become `reddit.com`.
pub fn normalize_domain(raw: &str) -> Result<String, &'static str> {
    let mut s = raw.trim().to_ascii_lowercase();
    if s.is_empty() {
        return Err("Enter an address like reddit.com");
    }

    // Strip optional `view-source:` prefix.
    if let Some(rest) = s.strip_prefix("view-source:") {
        s = rest.trim().to_string();
    }
    // Strip URL scheme only when `://` appears before any path/query/fragment delimiter.
    if let Some((scheme, rest)) = s.split_once("://") {
        let valid_scheme = !scheme.is_empty()
            && !scheme.contains(['/', '?', '#', '\\'])
            && scheme.as_bytes()[0].is_ascii_alphabetic()
            && scheme
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'));
        if valid_scheme {
            s = rest.to_string();
        }
    }
    // Strip path, query, fragment BEFORE stripping userinfo so `@` in paths (e.g. youtube.com/@handle) works.
    if let Some((authority, _)) = s.split_once(['/', '?', '#', '\\']) {
        s = authority.to_string();
    }
    // Strip userinfo if present.
    if let Some((_, rest)) = s.rsplit_once('@') {
        s = rest.to_string();
    }
    // Strip port if present.
    if let Some((host, _)) = s.split_once(':') {
        s = host.to_string();
    }
    // Strip leading/trailing dots.
    s = s.trim_matches('.').to_string();

    // Collapse leading `www.` only when `expanded_hosts()` will re-expand it (apex-like domains).
    if let Some(stripped) = s.strip_prefix("www.")
        && is_apex_like(stripped)
    {
        s = stripped.to_string();
    }

    if !is_valid_hostname(&s) {
        return Err("Enter an address like reddit.com");
    }
    if is_protected_host(&s) {
        return Err("This computer can't be blocked");
    }
    Ok(s)
}

/// For the side with administrator rights, which checks every name again.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub fn may_block(host: &str) -> bool {
    is_valid_hostname(host) && !is_protected_host(host) && !host.bytes().any(|b| b.is_ascii_uppercase())
}

fn is_valid_hostname(host: &str) -> bool {
    if host.is_empty() || host.len() > 253 || !host.contains('.') {
        return false;
    }
    for label in host.split('.') {
        if label.is_empty() || label.len() > 63 {
            return false;
        }
        let bytes = label.as_bytes();
        if !bytes[0].is_ascii_alphanumeric() || !bytes[bytes.len() - 1].is_ascii_alphanumeric() {
            return false;
        }
        if !bytes.iter().all(|b| b.is_ascii_alphanumeric() || *b == b'-') {
            return false;
        }
    }
    // Reject pure IP addresses (last label must have at least one letter).
    let tld = host.rsplit('.').next().unwrap_or("");
    tld.len() >= 2 && tld.bytes().any(|b| b.is_ascii_alphabetic())
}

fn is_protected_host(host: &str) -> bool {
    let h = host.trim().to_ascii_lowercase();
    matches!(
        h.as_str(),
        "localhost" | "ip6-localhost" | "ip6-loopback"
    ) || h.ends_with(".localhost")
        || h.ends_with(".localdomain")
        || h.ends_with(".local")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_pasted_addresses() {
        assert_eq!(normalize_domain("https://www.Reddit.com/r/x?y#z").unwrap(), "reddit.com");
        assert_eq!(normalize_domain("news.ycombinator.com/newest").unwrap(), "news.ycombinator.com");
        for bad in ["", "reddit", "not a site", "localhost", "wiki.localdomain", "127.0.0.1", "a.com;rm -rf /", "-a.com"] {
            assert!(normalize_domain(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn covers_companions_of_sites_that_are_on() {
        let site = |d: &str, on| Site { domain: d.into(), on };
        let h = hosts(&[site("reddit.com", true), site("x.com", false), site("lobste.rs", true)]);
        assert!(h.contains(&"old.reddit.com".into()) && h.contains(&"www.lobste.rs".into()));
        assert!(!h.iter().any(|h| h.contains("x.com")));
    }
}
