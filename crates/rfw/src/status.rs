//! `rfw status`: the counters of every rule in table inet rustino, from `nft -j list table`.

use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Counter {
    pub chain: String,
    pub comment: String,
    pub packets: u64,
    pub bytes: u64,
}

pub fn parse(json: &str) -> Result<Vec<Counter>, String> {
    let v: Value = serde_json::from_str(json).map_err(|e| format!("nft -j output: {e}"))?;
    let items = v.get("nftables").and_then(Value::as_array).ok_or("nft -j output: no \"nftables\" array")?;
    let mut out = Vec::new();
    for item in items {
        let Some(rule) = item.get("rule") else { continue };
        let chain = rule.get("chain").and_then(Value::as_str).unwrap_or("?").to_string();
        let comment = rule.get("comment").and_then(Value::as_str).unwrap_or("").to_string();
        let Some(exprs) = rule.get("expr").and_then(Value::as_array) else { continue };
        for e in exprs {
            if let Some(c) = e.get("counter") {
                let n = |k: &str| c.get(k).and_then(Value::as_u64).unwrap_or(0);
                out.push(Counter { chain: chain.clone(), comment: comment.clone(), packets: n("packets"), bytes: n("bytes") });
            }
        }
    }
    Ok(out)
}

fn human(bytes: u64) -> String {
    const U: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut v = bytes as f64;
    let mut i = 0;
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 { format!("{bytes} B") } else { format!("{v:.1} {}", U[i]) }
}

pub fn render(counters: &[Counter], all: bool) -> String {
    let mut s = format!("{:<18} {:>10} {:>11}  {}\n", "chain", "packets", "bytes", "rule");
    let mut hidden = 0;
    for c in counters {
        if !all && c.packets == 0 {
            hidden += 1;
            continue;
        }
        let comment = c.comment.strip_prefix("rfw: ").unwrap_or(&c.comment);
        s.push_str(&format!("{:<18} {:>10} {:>11}  {}\n", c.chain, c.packets, human(c.bytes), comment));
    }
    if hidden > 0 {
        s.push_str(&format!("({hidden} rules with no packets yet; rfw status --all shows them)\n"));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{"nftables": [
      {"metainfo": {"version": "1.1.3", "json_schema_version": 1}},
      {"table": {"family": "inet", "name": "rustino", "handle": 7}},
      {"chain": {"family": "inet", "table": "rustino", "name": "input", "handle": 1}},
      {"rule": {"family": "inet", "table": "rustino", "chain": "input", "handle": 4, "comment": "rfw: loopback",
                "expr": [{"match": {"op": "==", "left": {"meta": {"key": "iif"}}, "right": "lo"}}, {"accept": null}]}},
      {"rule": {"family": "inet", "table": "rustino", "chain": "input_wan", "handle": 40, "comment": "rfw: Allow-SSH-WAN",
                "expr": [{"match": {"op": "==", "left": {"payload": {"protocol": "tcp", "field": "dport"}}, "right": 22}},
                         {"counter": {"packets": 12, "bytes": 3072}}, {"accept": null}]}},
      {"rule": {"family": "inet", "table": "rustino", "chain": "reject_from_wan", "handle": 50,
                "expr": [{"counter": {"packets": 0, "bytes": 0}}, {"jump": {"target": "handle_reject"}}]}}
    ]}"#;

    #[test]
    fn parses_counters() {
        let c = parse(SAMPLE).unwrap();
        assert_eq!(c.len(), 2, "rules without a counter are skipped");
        assert_eq!(c[0], Counter { chain: "input_wan".into(), comment: "rfw: Allow-SSH-WAN".into(), packets: 12, bytes: 3072 });
        let r = render(&c, false);
        assert!(r.contains("Allow-SSH-WAN") && r.contains("3.0 KiB") && r.contains("1 rules with no packets"));
        assert!(render(&c, true).contains("reject_from_wan"));
        assert!(parse("not json").is_err());
        assert!(parse("{}").is_err());
    }
}
