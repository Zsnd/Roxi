use super::rules::{PROVIDERS, RuleFiles};
use crate::model::{
    Capture, Exit, LOCAL_NETS, LOCAL_SUFFIXES, Policy, RuleKind, Settings, ordered_rules,
};
use anyhow::{Result, ensure};
use serde_json::{Value, json};

fn ip_rule(cidr: &str, action: &str) -> String {
    let kind = if cidr.contains(':') {
        "IP-CIDR6"
    } else {
        "IP-CIDR"
    };
    format!("{kind},{cidr},{action},no-resolve")
}

fn rules(s: &Settings) -> Vec<String> {
    let mut list: Vec<_> = LOCAL_SUFFIXES
        .iter()
        .map(|suffix| format!("DOMAIN-SUFFIX,{suffix},DIRECT"))
        .collect();
    list.extend(LOCAL_NETS.iter().map(|net| ip_rule(net, "DIRECT")));
    // Restrict self-bypass to intercepted TUN sockets. Explicit local CONNECT
    // requests from the rules updater still follow the normal rule chain.
    if s.capture == Capture::Tun
        && let Ok(exe) = std::env::current_exe()
        && let Some(path) = exe.to_str()
    {
        let process = if path.contains(['(', ')', ',']) {
            // Avoid letting a literal path split the logic rule. The core's
            // PROCESS-PATH-REGEX uses case-insensitive regexp2 on Windows.
            let mut literal = String::new();
            for ch in path.chars() {
                if ch.is_ascii_punctuation() {
                    literal.push_str(&format!("\\x{:02x}", ch as u8));
                } else {
                    literal.push(ch);
                }
            }
            format!("PROCESS-PATH-REGEX,^{literal}$")
        } else {
            format!("PROCESS-PATH,{path}")
        };
        list.push(format!("AND,((IN-TYPE,TUN),({process})),DIRECT"));
    }
    if s.policy == Policy::Rule {
        for r in ordered_rules(&s.rules) {
            let action = if r.exit == Exit::Direct {
                "DIRECT"
            } else {
                "HY2"
            };
            let value = r.value;
            list.push(match r.kind {
                RuleKind::Domain => format!("DOMAIN,{value},{action}"),
                RuleKind::Wildcard => format!("DOMAIN-WILDCARD,{value},{action}"),
                RuleKind::Suffix => format!("DOMAIN-SUFFIX,{value},{action}"),
                RuleKind::Cidr => ip_rule(&value, action),
                RuleKind::ProcessPath => format!("PROCESS-PATH,{value},{action}"),
                RuleKind::ProcessName => format!("PROCESS-NAME,{value},{action}"),
            })
        }
        for p in &PROVIDERS {
            let flags = if p.behavior == "ipcidr" {
                ",no-resolve"
            } else {
                ""
            };
            list.push(format!("RULE-SET,{},{}{flags}", p.id, p.exit));
        }
    }
    list.push(
        if s.policy == Policy::Direct {
            "MATCH,DIRECT"
        } else {
            "MATCH,HY2"
        }
        .into(),
    );
    list
}

pub(super) fn build(
    settings: &Settings,
    port: u16,
    api_port: u16,
    secret: &str,
    files: Option<RuleFiles>,
) -> Result<Value> {
    let s = settings.normalized()?;
    ensure!(
        s.policy == Policy::Direct || s.server.is_some(),
        "请先添加 Hysteria 2 服务器"
    );
    let mut proxies = Vec::new();
    if let Some(server) = &s.server {
        let mut p = json!({"name":"HY2","type":"hysteria2","server":server.host,
            "port":server.port,"password":server.password,"skip-cert-verify":false,"udp":true});
        if !server.sni.is_empty() {
            p["sni"] = json!(server.sni);
        }
        if !server.fingerprint.is_empty() {
            p["fingerprint"] = json!(server.fingerprint);
        }
        if !server.up.is_empty() {
            p["up"] = json!(server.up);
        }
        if !server.down.is_empty() {
            p["down"] = json!(server.down);
        }
        if !server.obfs.is_empty() {
            p["obfs"] = json!(server.obfs);
            p["obfs-password"] = json!(server.obfs_password);
        }
        proxies.push(p);
    }
    let mut providers = json!({});
    if s.policy == Policy::Rule {
        let Some(files) = files else {
            anyhow::bail!("按规则模式需要可用规则")
        };
        for (provider, path) in PROVIDERS.iter().zip(files) {
            providers[provider.id] = json!({
                "type":"file","behavior":provider.behavior,"format":"mrs","path":path
            });
        }
    }
    let tun = s.capture == Capture::Tun;
    let local: Vec<_> = LOCAL_SUFFIXES
        .iter()
        .map(|suffix| format!("+.{suffix}"))
        .collect();
    let mut lan_policy = json!({});
    for suffix in &local {
        lan_policy[suffix] = json!(["system://"]);
    }
    // In TUN mode FakeIP preserves domain routing until a destination is
    // selected. LAN and node bootstrap queries cannot depend on the tunnel.
    let dns = if tun {
        let resolver = if s.policy == Policy::Direct {
            "system://"
        } else {
            "https://1.1.1.1/dns-query#HY2"
        };
        json!({
            "enable":true, "ipv6":true, "enhanced-mode":"fake-ip",
            "fake-ip-range":"198.18.0.1/16", "fake-ip-range6":"fdfe:dcba:9876::1/64",
            "fake-ip-filter":local,"use-hosts":true,"use-system-hosts":true,
            "nameserver":[resolver],"nameserver-policy":lan_policy,
            "direct-nameserver":["system://"],"direct-nameserver-follow-policy":false,
            "proxy-server-nameserver":["system://"]
        })
    } else {
        json!({"enable":false,"ipv6":true})
    };
    let mut cfg = json!({
        "mode":"rule","log-level":"silent","ipv6":true,
        "mixed-port":port,"external-controller":format!("127.0.0.1:{api_port}"),
        "secret":secret,"allow-lan":false,"bind-address":"127.0.0.1",
        "find-process-mode":"always","geo-auto-update":false,
        "profile":{"store-selected":false,"store-fake-ip":false},
        "tun":{"enable":tun,"device":"Roxi","stack":"mixed","auto-route":true,
            "auto-detect-interface":true,"strict-route":true,"dns-mode":"hijack",
            "dns-hijack":["any:53","tcp://any:53"],"inet6-address":["fdfe:dcba:9876::1/126"]},
        "dns":dns, "proxies":proxies, "rule-providers":providers,"rules":rules(&s)
    });
    if let Some(server) = &s.server
        && !server.ca_pem.trim().is_empty()
        && server.fingerprint.is_empty()
    {
        // This misspelling is the key accepted by Mihomo v1.19.36.
        cfg["tls"] = json!({"custom-certifactes":[server.ca_pem]});
    }
    Ok(cfg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Rule, Server};

    #[test]
    fn tun_self_bypass_does_not_force_the_explicit_update_proxy_direct() {
        let s = Settings {
            capture: Capture::Tun,
            ..Default::default()
        };
        let list = rules(&s);
        let path = std::env::current_exe().unwrap();
        let app = path.to_str().unwrap();
        assert!(!list.contains(&format!("PROCESS-PATH,{app},DIRECT")));
        assert!(
            list.iter()
                .any(|r| r.contains("(IN-TYPE,TUN)") && r.ends_with(",DIRECT"))
        );
    }

    #[test]
    fn explicit_rules_beat_country_and_match() {
        let mut s = Settings {
            server: Some(Server {
                host: "example.net".into(),
                password: "not-logged".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        for (kind, value) in [
            (RuleKind::ProcessName, "browser.exe"),
            (RuleKind::ProcessPath, r"C:\Apps\browser.exe"),
            (RuleKind::Cidr, "2400::/20"),
            (RuleKind::Suffix, "example.org"),
            (RuleKind::Wildcard, "*.example.org"),
            (RuleKind::Domain, "www.example.org"),
        ] {
            s.rules.push(Rule {
                kind,
                value: value.into(),
                enabled: true,
                exit: Exit::Proxy,
            });
        }
        s.rules.push(Rule {
            kind: RuleKind::Domain,
            value: "services.googleapis.cn".into(),
            enabled: true,
            exit: Exit::Direct,
        });
        let list = rules(&s);
        assert_eq!(
            &list[list.len() - 16..],
            &[
                "DOMAIN,www.example.org,HY2",
                "DOMAIN,services.googleapis.cn,DIRECT",
                "DOMAIN-WILDCARD,*.example.org,HY2",
                "DOMAIN-SUFFIX,example.org,HY2",
                "IP-CIDR6,2400::/20,HY2,no-resolve",
                r"PROCESS-PATH,C:\Apps\browser.exe,HY2",
                "PROCESS-NAME,browser.exe,HY2",
                "RULE-SET,google,HY2",
                "RULE-SET,cn-domain,DIRECT",
                "RULE-SET,microsoft-cn,DIRECT",
                "RULE-SET,apple-cn,DIRECT",
                "RULE-SET,gfw,HY2",
                "RULE-SET,openai,HY2",
                "RULE-SET,github,HY2",
                "RULE-SET,cn-ip,DIRECT,no-resolve",
                "MATCH,HY2"
            ]
        );
        s.policy = Policy::Global;
        let global = rules(&s);
        assert!(global.contains(&"IP-CIDR,127.0.0.0/8,DIRECT,no-resolve".into()));
        assert!(global.contains(&"IP-CIDR6,fc00::/7,DIRECT,no-resolve".into()));
        assert!(!global.iter().any(|l| l.contains("example.org")));
        assert!(!global.iter().any(|l| l.starts_with("RULE-SET,")));
        assert_eq!(global.last().unwrap(), "MATCH,HY2");
        s.policy = Policy::Direct;
        assert!(!rules(&s).iter().any(|l| l.starts_with("RULE-SET,")));
        assert_eq!(rules(&s).last().unwrap(), "MATCH,DIRECT");
    }

    #[test]
    fn rule_mode_stages_every_provider_with_its_own_file() -> Result<()> {
        let settings = Settings {
            server: Some(Server {
                host: "example.net".into(),
                password: "not-logged".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let files = std::array::from_fn(|i| format!("{i}.mrs"));
        let cfg = build(&settings, 9091, 9092, "key", Some(files))?;
        let providers = cfg["rule-providers"].as_object().unwrap();
        assert_eq!(providers.len(), 8);
        for (i, id) in [
            "google",
            "cn-domain",
            "microsoft-cn",
            "apple-cn",
            "gfw",
            "openai",
            "github",
            "cn-ip",
        ]
        .iter()
        .enumerate()
        {
            let p = &providers[*id];
            assert_eq!(p["path"], format!("{i}.mrs"));
            assert_eq!(
                p["behavior"],
                if *id == "cn-ip" { "ipcidr" } else { "domain" }
            );
            assert_eq!(p["format"], "mrs");
        }
        Ok(())
    }

    #[test]
    fn no_secret_leaves_local_interface() -> Result<()> {
        let mut s = Settings::default();
        assert!(build(&s, 9091, 9092, "key", None).is_err());
        s.policy = Policy::Direct;
        let cfg = build(&s, 9091, 9092, "key", None)?;
        assert_eq!(cfg["external-controller"], "127.0.0.1:9092");
        assert_eq!(cfg["allow-lan"], false);
        assert_eq!(cfg["tun"]["enable"], false);
        assert_eq!(cfg["dns"]["enable"], false);
        Ok(())
    }
}
