use std::fmt;

use serde::de::{IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A `key: command` map, as written in `tui.keys` and `desktop.keys`.
///
/// Each app parses its own key syntax and command names. Entries that are not
/// text on both sides are kept as `problems`, so they never stop the config
/// from loading and the app can report them with its own.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeysConfig {
    pub entries: Vec<KeyEntry>,
    pub problems: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyEntry {
    pub key: String,
    pub command: String,
}

impl KeysConfig {
    /// Whether there is nothing to write back to a config file.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Settings read by Aven Desktop.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesktopConfig {
    #[serde(default, skip_serializing_if = "KeysConfig::is_empty")]
    pub keys: KeysConfig,
}

impl DesktopConfig {
    pub(super) fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }
}

impl Serialize for KeysConfig {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.entries.len()))?;
        for entry in &self.entries {
            map.serialize_entry(&entry.key, &entry.command)?;
        }
        map.end()
    }
}

impl<'de> Deserialize<'de> for KeysConfig {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(match Node::deserialize(deserializer)? {
            Node::Map(keys) => keys,
            Node::Null => Self::default(),
            Node::Scalar(_) | Node::Seq => Self {
                entries: Vec::new(),
                problems: vec!["expected a map of `key: command` entries".to_string()],
            },
        })
    }
}

/// The text of a scalar key. Reading it as a string keeps `1` and `n`, which
/// YAML types as a number and a boolean, as they were written.
struct KeyText(Option<String>);

impl<'de> Deserialize<'de> for KeyText {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(Self(String::deserialize(deserializer).ok()))
    }
}

/// Any YAML value. Reading one never fails on its type.
enum Node {
    Map(KeysConfig),
    Seq,
    Null,
    Scalar(String),
}

impl<'de> Deserialize<'de> for Node {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(NodeVisitor)
    }
}

struct NodeVisitor;

impl<'de> Visitor<'de> for NodeVisitor {
    type Value = Node;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a map of keys to command names")
    }

    fn visit_bool<E>(self, value: bool) -> Result<Node, E> {
        Ok(Node::Scalar(value.to_string()))
    }

    fn visit_i64<E>(self, value: i64) -> Result<Node, E> {
        Ok(Node::Scalar(value.to_string()))
    }

    fn visit_i128<E>(self, value: i128) -> Result<Node, E> {
        Ok(Node::Scalar(value.to_string()))
    }

    fn visit_u64<E>(self, value: u64) -> Result<Node, E> {
        Ok(Node::Scalar(value.to_string()))
    }

    fn visit_u128<E>(self, value: u128) -> Result<Node, E> {
        Ok(Node::Scalar(value.to_string()))
    }

    fn visit_f64<E>(self, value: f64) -> Result<Node, E> {
        Ok(Node::Scalar(value.to_string()))
    }

    fn visit_str<E>(self, value: &str) -> Result<Node, E> {
        Ok(Node::Scalar(value.to_string()))
    }

    fn visit_bytes<E>(self, _value: &[u8]) -> Result<Node, E> {
        Ok(Node::Scalar("binary data".to_string()))
    }

    fn visit_unit<E>(self) -> Result<Node, E> {
        Ok(Node::Null)
    }

    fn visit_none<E>(self) -> Result<Node, E> {
        Ok(Node::Null)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<Node, A::Error> {
        while items.next_element::<IgnoredAny>()?.is_some() {}
        Ok(Node::Seq)
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Node, A::Error> {
        let mut keys = KeysConfig::default();
        while let Some((KeyText(key), value)) = map.next_entry::<KeyText, Node>()? {
            match (key, value) {
                (Some(key), Node::Scalar(command)) => keys.entries.push(KeyEntry { key, command }),
                (Some(key), Node::Null) => {
                    keys.problems
                        .push(format!("`{key}`: names no command; use none to unbind it"));
                }
                (Some(key), Node::Map(_) | Node::Seq) => {
                    keys.problems
                        .push(format!("`{key}`: expected one command name"));
                }
                (None, Node::Scalar(command)) => {
                    keys.problems.push(format!(
                        "the key for {command} is not text; put it in quotes"
                    ));
                }
                (None, _) => keys
                    .problems
                    .push("a key is not text; put it in quotes".to_string()),
            }
        }
        Ok(Node::Map(keys))
    }
}

#[cfg(test)]
mod tests {
    use super::super::AppConfig;
    use super::super::test_support::load_config;
    use super::*;

    fn pairs(keys: &KeysConfig) -> Vec<(&str, &str)> {
        keys.entries
            .iter()
            .map(|entry| (entry.key.as_str(), entry.command.as_str()))
            .collect()
    }

    #[test]
    fn both_apps_load_keys_in_written_order_without_reading_them() {
        let config = load_config(
            "tui:\n  keys:\n    g j: scope-project\n    g p: none\ndesktop:\n  keys:\n    cmd-p: no-such-command\n",
        )
        .unwrap();

        assert_eq!(
            pairs(&config.tui.keys),
            [("g j", "scope-project"), ("g p", "none")]
        );
        assert_eq!(pairs(&config.desktop.keys), [("cmd-p", "no-such-command")]);
        assert!(config.tui.keys.problems.is_empty());
    }

    #[test]
    fn keys_yaml_does_not_type_as_strings_keep_their_text() {
        let config = load_config(
            "tui:\n  keys:\n    1: a\n    0: b\n    y: c\n    n: d\n    N: e\n    1.0: f\n",
        )
        .unwrap();

        assert_eq!(
            pairs(&config.tui.keys),
            [
                ("1", "a"),
                ("0", "b"),
                ("y", "c"),
                ("n", "d"),
                ("N", "e"),
                ("1.0", "f")
            ]
        );
    }

    #[test]
    fn malformed_entries_become_problems_and_leave_the_rest() {
        for section in ["tui", "desktop"] {
            let config = load_config(&format!(
                "{section}:\n  keys:\n    a: [x, y]\n    b: {{c: d, e: f}}\n    g:\n    ~: quit\n    [h, i]: help\n    j: 5\n    z: last\n",
            ))
            .unwrap();
            let keys = if section == "tui" {
                &config.tui.keys
            } else {
                &config.desktop.keys
            };

            assert_eq!(pairs(keys), [("j", "5"), ("z", "last")]);
            assert_eq!(keys.problems.len(), 5, "{:?}", keys.problems);
        }
    }

    #[test]
    fn a_section_that_is_not_a_map_loads_with_a_problem() {
        for value in ["5", "true", "text", "[a, b]"] {
            let config = load_config(&format!("tui:\n  keys: {value}\n")).unwrap();
            assert_eq!(config.tui.keys.problems.len(), 1, "{value}");
        }
        for yaml in ["tui:\n  keys:\n", "tui:\n  keys: {}\n", "desktop:\n"] {
            let config = load_config(yaml).unwrap();
            assert!(config.tui.keys.is_empty(), "{yaml}");
            assert!(config.desktop.keys.is_empty(), "{yaml}");
        }
    }

    #[test]
    fn keys_round_trip_and_stay_out_of_the_default_config() {
        let config = load_config(
            "tui:\n  keys:\n    n: quit\n    ':': none\ndesktop:\n  keys:\n    1: help\n",
        )
        .unwrap();
        let reloaded = load_config(&serde_saphyr::to_string(&config).unwrap()).unwrap();
        assert_eq!(reloaded.tui.keys, config.tui.keys);
        assert_eq!(reloaded.desktop, config.desktop);

        let text = serde_saphyr::to_string(&AppConfig::default()).unwrap();
        assert!(!text.contains("keys:"), "{text}");
        assert!(!text.contains("desktop:"), "{text}");
    }
}
