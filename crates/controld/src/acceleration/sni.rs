use super::Profile;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, io, net::Ipv4Addr};

#[derive(Clone, Default, Deserialize, Serialize)]
pub struct SniConfig {
    pub hosts: String,
    pub default_ip: Option<Ipv4Addr>,
    pub port_offset: i32,
    pub extension_port: u16,
    pub update_port: u16,
}

fn relay_ip(value: &str) -> Option<Ipv4Addr> {
    let ip = value.parse::<Ipv4Addr>().ok()?;
    (!ip.is_unspecified()
        && !ip.is_loopback()
        && !ip.is_multicast()
        && !ip.is_broadcast()
        && !ip.is_link_local())
    .then_some(ip)
}

impl Profile {
    pub(super) fn route_sni_hosts(&self) -> String {
        let hosts = |key| self.domain_rules(key).collect::<Vec<_>>().join("_");
        let mut rules = hosts("tun2proxy_sni_host2");
        let cdn = hosts("cdn_sni_host2");
        // The 5256 callback skips the '!' form and strips a leading '#' before appending.
        if !cdn.is_empty() && !cdn.starts_with('!') {
            if !rules.is_empty() {
                rules.push('_');
            }
            rules.push_str(cdn.strip_prefix('#').unwrap_or(&cdn));
        }
        rules
    }

    pub(crate) fn route_sni(&self, index: usize) -> io::Result<SniConfig> {
        let node = self
            .nodes()
            .get(index)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "游戏配置缺少所选节点"))?;
        let port = |key: &str, min| {
            let Some(value) = self.fields.get(key) else {
                return Ok(0);
            };
            value
                .as_i64()
                .filter(|v| (min..=65_535).contains(v))
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "域名规则端口无效"))
        };
        Ok(SniConfig {
            hosts: self.route_sni_hosts(),
            default_ip: node
                .get("sni_ip")
                .and_then(|v| v.as_str())
                .and_then(relay_ip),
            port_offset: port("sni_port_map", -65_535)? as i32,
            extension_port: port("sni_ext_port_map", 0)? as u16,
            update_port: port("update_sni_ext_port_map", 0)? as u16,
        })
    }
}

impl SniConfig {
    // The DLL uses the node's default for rules without their own target.
    // Leave rule ordering, prefixes and matching to the DLL.
    pub fn relays(&self) -> BTreeSet<Ipv4Addr> {
        self.hosts
            .split('_')
            .filter_map(|rule| rule.split_once(' ').map(|(_, targets)| targets))
            .flat_map(|targets| targets.split(','))
            .filter_map(|target| relay_ip(target.split(':').next()?.trim()))
            .chain(self.default_ip)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn combines_node_default_and_explicit_relays_without_rewriting_rules() {
        let rules = r"!first\.example 192.0.2.89:1,192.0.2.90_++other.example 192.0.2.91_default.example_ignored localhost";
        let config = SniConfig {
            hosts: rules.into(),
            default_ip: Some(Ipv4Addr::new(192, 0, 2, 92)),
            ..Default::default()
        };
        assert_eq!(
            config.relays(),
            BTreeSet::from([89, 90, 91, 92].map(|last| Ipv4Addr::new(192, 0, 2, last)))
        );
    }

    #[test]
    fn default_is_specific_to_the_selected_node_and_optional() {
        let profile = Profile::from_reply(
            serde_json::from_value(json!({
                "result": 200,
                "sni_port_map": -1,
                "sni_ext_port_map": 8443,
                "update_sni_ext_port_map": 9443,
                "tun2proxy_sni_host2": ["one.example", "two.example 192.0.2.1"],
                "array": [{"sni_ip": "192.0.2.2"}, {}, {"sni_ip": "127.0.0.1"}, {"sni_ip": "invalid"}]
            }))
            .unwrap(),
            "game",
            "sid",
            1,
        )
        .unwrap();
        let first = profile.route_sni(0).unwrap();
        assert_eq!(first.default_ip, Some(Ipv4Addr::new(192, 0, 2, 2)));
        assert_eq!(first.hosts, "one.example_two.example 192.0.2.1");
        assert_eq!(
            (first.port_offset, first.extension_port, first.update_port),
            (-1, 8443, 9443)
        );
        for index in 1..4 {
            let sni = profile.route_sni(index).unwrap();
            assert_eq!(sni.default_ip, None);
            assert_eq!(sni.relays(), BTreeSet::from([Ipv4Addr::new(192, 0, 2, 1)]));
        }
    }
}
